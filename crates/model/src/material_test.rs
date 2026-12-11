//! Material test array (Studio's Applications ▸ Material test array): a grid of
//! ordinary cells, each with its own processing settings, and text labels that
//! name the values. The layout is pure; the controller adds it to a document.
use crate::material_context::{ProfileOrigin, RetainedProfile, VectorAssignment, VectorOperation};
use crate::model::{DocumentError, Point, ProcessSettings, Shape};
use crate::raster::{EngraveSettings, RasterAssetRef};
use crate::text::{FontRef, TextPlacement, TextSpec};
use serde::{Deserialize, Serialize};

/// Cell size of a Score, Engrave or Bitmap cell (Studio's 15 × 11.49 mm); Cut
/// cells are squares of the cell height.
pub const CELL_WIDTH_MM: f64 = 15.;
pub const CELL_HEIGHT_MM: f64 = 11.49;
pub const MAX_COUNT: u8 = 20;
pub const MAX_SPACING_MM: f64 = 50.;
pub const MAX_TITLE_CHARS: usize = 100;
/// Labels are scored at 50 % and 150 mm/s, as in Studio.
pub const LABEL_SETTINGS: ProcessSettings = ProcessSettings {
    power_percent: 50.,
    speed_mm_s: 150.,
    passes: 1,
    cut_options: crate::model::CutOptions::OFF,
};
const LABEL_PT: f64 = 8.;
const TITLE_PT: f64 = 11.;
/// Width of the row-value column left of the cells.
const ROW_LABEL_MM: f64 = 12.;

/// How the cells are processed: Studio's Score, Engrave, Cut and Bitmap
/// Engraving. Bitmap cells are black images engraved with their own settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TestOperation {
    Score,
    Fill,
    Cut,
    Bitmap,
}
impl From<VectorOperation> for TestOperation {
    fn from(operation: VectorOperation) -> Self {
        match operation {
            // Test grids are laser only; a foil or Info object seeds a Score grid.
            VectorOperation::Score | VectorOperation::Foil | VectorOperation::Info => Self::Score,
            VectorOperation::Fill => Self::Fill,
            VectorOperation::Cut => Self::Cut,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TestParameter {
    Power,
    Speed,
    Passes,
    /// Focus offset in mm (a focus test): each cell's Z is the Distance plus
    /// its value.
    Focus,
}
impl TestParameter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Power => "Power (%)",
            Self::Speed => "Speed (mm/s)",
            Self::Passes => "Passes",
            Self::Focus => "Focus offset (mm)",
        }
    }
    fn set(self, settings: &mut ProcessSettings, value: f64) {
        match self {
            Self::Power => settings.power_percent = value,
            Self::Speed => settings.speed_mm_s = value,
            Self::Passes => settings.passes = value as u8,
            Self::Focus => settings.cut_options.focus_offset_mm = value,
        }
    }
    /// Values are whole numbers, or tenths of a millimetre for focus.
    fn round(self, value: f64) -> f64 {
        let step = if self == Self::Focus { 10. } else { 1. };
        // Adding zero turns -0 into 0, so labels never read "-0".
        (value * step).round() / step + 0.
    }
}

/// One axis: `count` values spaced linearly from `min` to `max`, rounded to
/// whole numbers (tenths for focus), with `spacing_mm` between cells.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TestAxis {
    pub parameter: TestParameter,
    pub min: f64,
    pub max: f64,
    #[schemars(range(min = 1, max = 20))]
    pub count: u8,
    #[schemars(range(min = 0, max = 50))]
    pub spacing_mm: f64,
}
impl TestAxis {
    pub fn values(&self) -> Vec<f64> {
        let steps = f64::from(self.count.max(1) - 1).max(1.);
        (0..self.count)
            .map(|i| {
                self.parameter
                    .round(self.min + (self.max - self.min) * f64::from(i) / steps)
            })
            .collect()
    }
    fn validate(&self, name: &str, operation: TestOperation) -> Result<(), DocumentError> {
        let engrave = matches!(operation, TestOperation::Fill | TestOperation::Bitmap);
        let (low, high, unit) = match (self.parameter, operation) {
            (TestParameter::Power, _) if engrave => (1., 100., " %"),
            (TestParameter::Power, _) => (0., 100., " %"),
            (TestParameter::Speed, _) => (1., 400., " mm/s"),
            (TestParameter::Passes, TestOperation::Fill) => {
                return Err("Engrave tests use one pass; choose Power or Speed".into());
            }
            (TestParameter::Passes, _) => (1., 10., ""),
            (TestParameter::Focus, _) if engrave => {
                return Err(
                    "Engrave and Bitmap tests can't change the focus; use Score or Cut".into(),
                );
            }
            (TestParameter::Focus, _) => {
                let max = crate::model::CutOptions::MAX_FOCUS_OFFSET_MM;
                (-max, max, " mm")
            }
        };
        let what = self.parameter.label();
        if !(1..=MAX_COUNT).contains(&self.count) {
            return Err(format!("{name} must be between 1 and {MAX_COUNT}").into());
        }
        if !(self.spacing_mm.is_finite() && (0. ..=MAX_SPACING_MM).contains(&self.spacing_mm)) {
            return Err(format!("{name} spacing must be between 0 and {MAX_SPACING_MM} mm").into());
        }
        if ![self.min, self.max]
            .iter()
            .all(|v| v.is_finite() && (low..=high).contains(v))
        {
            return Err(format!("{what} must be between {low} and {high}{unit}").into());
        }
        if self.min > self.max {
            return Err(format!("The minimum {what} is above the maximum").into());
        }
        Ok(())
    }
}

/// What to generate. `base` supplies the settings neither axis varies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialTestGrid {
    pub operation: TestOperation,
    #[schemars(length(max = 100))]
    pub title: String,
    pub columns: TestAxis,
    pub rows: TestAxis,
    pub base: ProcessSettings,
}
impl Default for MaterialTestGrid {
    fn default() -> Self {
        Self {
            operation: TestOperation::Score,
            title: "Score test".into(),
            columns: TestAxis {
                parameter: TestParameter::Power,
                min: 10.,
                max: 100.,
                count: 5,
                spacing_mm: 2.,
            },
            rows: TestAxis {
                parameter: TestParameter::Speed,
                min: 10.,
                max: 300.,
                count: 5,
                spacing_mm: 2.,
            },
            base: LABEL_SETTINGS,
        }
    }
}

/// One cell: its shape (id 0 until added) and its own settings.
#[derive(Clone, Debug, PartialEq)]
pub struct TestCell {
    pub column: usize,
    pub row: usize,
    pub shape: Shape,
    pub settings: ProcessSettings,
}

/// Cells with their top-left corner at (0, 0); labels lie above and left.
#[derive(Clone, Debug, PartialEq)]
pub struct TestLayout {
    pub cells: Vec<TestCell>,
    pub labels: Vec<(TextSpec, TextPlacement)>,
}

impl MaterialTestGrid {
    pub fn validate(&self) -> Result<(), DocumentError> {
        if self.columns.parameter == self.rows.parameter {
            return Err("Choose different parameters for the columns and rows".into());
        }
        self.columns.validate("Columns", self.operation)?;
        self.rows.validate("Rows", self.operation)?;
        if self.title.chars().count() > MAX_TITLE_CHARS {
            return Err(format!("The title is longer than {MAX_TITLE_CHARS} characters").into());
        }
        Ok(())
    }

    /// The cells and labels, or a plain refusal of out-of-range parameters.
    /// Columns run left to right from `min`; rows run top to bottom from `max`,
    /// as in Studio.
    pub fn layout(&self, font: &FontRef) -> Result<TestLayout, DocumentError> {
        self.validate()?;
        let (columns, mut rows) = (self.columns.values(), self.rows.values());
        rows.reverse();
        let size = match self.operation {
            TestOperation::Cut => CELL_HEIGHT_MM,
            _ => CELL_WIDTH_MM,
        };
        // Bitmap cells share one black image, 0.1 mm a pixel.
        let black = (self.operation == TestOperation::Bitmap)
            .then(|| {
                let (w, h) = (150, 115);
                let rgba = [0, 0, 0, 255].repeat(w * h);
                crate::raster::encode_png(w as u32, h as u32, &rgba)
                    .and_then(|png| crate::raster::decode_png(&png))
                    .map(RasterAssetRef::new)
                    .map_err(|e| DocumentError::Invalid(e.to_string()))
            })
            .transpose()?;
        let pitch = Point {
            x: CELL_WIDTH_MM + self.columns.spacing_mm,
            y: CELL_HEIGHT_MM + self.rows.spacing_mm,
        };
        let mut cells = Vec::with_capacity(columns.len() * rows.len());
        for (row, &row_value) in rows.iter().enumerate() {
            for (column, &column_value) in columns.iter().enumerate() {
                let mut settings = self.base;
                if self.operation == TestOperation::Fill {
                    settings.passes = 1;
                }
                self.columns.parameter.set(&mut settings, column_value);
                self.rows.parameter.set(&mut settings, row_value);
                settings.validate()?;
                let (x, y) = (
                    column as f64 * pitch.x + (CELL_WIDTH_MM - size) / 2.,
                    row as f64 * pitch.y,
                );
                let shape = match &black {
                    Some(asset) => Shape::Bitmap {
                        id: 0,
                        transform: crate::curves::CurveTransform {
                            scale_x: CELL_WIDTH_MM / f64::from(asset.info.pixel_width),
                            scale_y: CELL_HEIGHT_MM / f64::from(asset.info.pixel_height),
                            translate_x: x,
                            translate_y: y,
                            ..Default::default()
                        },
                        asset: asset.clone(),
                        engrave: EngraveSettings {
                            power_percent: settings.power_percent,
                            speed_mm_s: settings.speed_mm_s,
                            passes: settings.passes,
                            ..Default::default()
                        },
                    },
                    None => Shape::Rectangle {
                        corners: Default::default(),
                        id: 0,
                        reflection: Default::default(),
                        x,
                        y,
                        width: size,
                        height: CELL_HEIGHT_MM,
                        transform: Default::default(),
                    },
                };
                cells.push(TestCell {
                    column,
                    row,
                    shape,
                    settings,
                });
            }
        }
        let width = columns.len() as f64 * pitch.x - self.columns.spacing_mm;
        let height = rows.len() as f64 * pitch.y - self.rows.spacing_mm;
        let label = |text: String, size: f64, placement| {
            (TextSpec::new(text, font.clone(), size), placement)
        };
        let centered = |center_x_mm, baseline_y_mm| TextPlacement::Centered {
            center_x_mm,
            baseline_y_mm,
        };
        let mut labels = Vec::new();
        let title = self.title.trim();
        if !title.is_empty() {
            labels.push(label(title.into(), TITLE_PT, centered(width / 2., -11.)));
        }
        labels.push(label(
            self.columns.parameter.label().into(),
            LABEL_PT,
            centered(width / 2., -5.5),
        ));
        for (column, value) in columns.iter().enumerate() {
            let x = column as f64 * pitch.x + CELL_WIDTH_MM / 2.;
            labels.push(label(value.to_string(), LABEL_PT, centered(x, -1.5)));
        }
        for (row, value) in rows.iter().enumerate() {
            let y = row as f64 * pitch.y + CELL_HEIGHT_MM / 2. + 1.;
            labels.push(label(
                value.to_string(),
                LABEL_PT,
                centered(-ROW_LABEL_MM / 2., y),
            ));
        }
        labels.push(label(
            self.rows.parameter.label().into(),
            LABEL_PT,
            TextPlacement::TopLeft {
                left_x_mm: -ROW_LABEL_MM,
                top_y_mm: height + 1.5,
            },
        ));
        Ok(TestLayout { cells, labels })
    }

    /// A cell's binding: the test's operation, active, with the cell's
    /// settings. Bitmap cells carry their settings in the shape instead.
    pub fn cell_assignment(
        &self,
        shape_id: u64,
        settings: ProcessSettings,
    ) -> Option<VectorAssignment> {
        let mut binding = VectorAssignment::defaults(shape_id);
        let custom = |settings| RetainedProfile {
            settings,
            origin: ProfileOrigin::Custom,
        };
        binding.active_operation = match self.operation {
            TestOperation::Score => {
                binding.score = custom(settings);
                VectorOperation::Score
            }
            TestOperation::Cut => {
                binding.cut = custom(settings);
                VectorOperation::Cut
            }
            TestOperation::Fill => {
                let fill = &mut binding.fill;
                fill.settings.power_percent = settings.power_percent;
                fill.settings.speed_mm_s = settings.speed_mm_s;
                fill.settings.passes = settings.passes;
                fill.origin = ProfileOrigin::Custom;
                VectorOperation::Fill
            }
            TestOperation::Bitmap => return None,
        };
        Some(binding)
    }

    /// A label's binding: Score at [`LABEL_SETTINGS`].
    pub fn label_assignment(shape_id: u64) -> VectorAssignment {
        let mut binding = VectorAssignment::defaults(shape_id);
        binding.score = RetainedProfile {
            settings: LABEL_SETTINGS,
            origin: ProfileOrigin::Custom,
        };
        binding
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font() -> FontRef {
        crate::text::FontRegistry::bundled().list()[0].clone()
    }

    #[test]
    fn studio_defaults_give_five_by_five_cells_and_labels() {
        let grid = MaterialTestGrid::default();
        assert_eq!(grid.columns.values(), [10., 33., 55., 78., 100.]);
        let layout = grid.layout(&font()).unwrap();
        assert_eq!(layout.cells.len(), 25);
        // Title, two axis names, five column and five row values.
        assert_eq!(layout.labels.len(), 13);
        let top_left = &layout.cells[0];
        assert_eq!((top_left.column, top_left.row), (0, 0));
        assert_eq!(top_left.settings.power_percent, 10.);
        assert_eq!(top_left.settings.speed_mm_s, 300.);
        let last = &layout.cells[24];
        assert_eq!(last.settings.power_percent, 100.);
        assert_eq!(last.settings.speed_mm_s, 10.);
        assert_eq!(last.shape.bounds(), (68., 53.96, 15., 11.49));
        let texts: Vec<_> = layout.labels.iter().map(|(s, _)| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Score test",
                "Power (%)",
                "10",
                "33",
                "55",
                "78",
                "100",
                "300",
                "228",
                "155",
                "83",
                "10",
                "Speed (mm/s)"
            ]
        );
    }

    #[test]
    fn passes_axis_and_cut_squares() {
        let grid = MaterialTestGrid {
            operation: TestOperation::Cut,
            title: " ".into(),
            columns: TestAxis {
                parameter: TestParameter::Passes,
                min: 1.,
                max: 4.,
                count: 4,
                spacing_mm: 0.,
            },
            base: ProcessSettings {
                power_percent: 80.,
                speed_mm_s: 5.,
                passes: 1,
                cut_options: crate::model::CutOptions::OFF,
            },
            ..Default::default()
        };
        let layout = grid.layout(&font()).unwrap();
        assert_eq!(layout.labels.len(), 11, "a blank title adds no label");
        let passes: Vec<_> = layout.cells[..4]
            .iter()
            .map(|c| c.settings.passes)
            .collect();
        assert_eq!(passes, [1, 2, 3, 4]);
        assert!(layout.cells.iter().all(|c| c.settings.power_percent == 80.));
        let (x, _, w, h) = layout.cells[1].shape.bounds();
        assert_eq!((w, h), (CELL_HEIGHT_MM, CELL_HEIGHT_MM));
        assert!((x - (15. + (15. - 11.49) / 2.)).abs() < 1e-9);
        let binding = grid.cell_assignment(7, layout.cells[3].settings).unwrap();
        assert_eq!(binding.active_operation, VectorOperation::Cut);
        assert_eq!(binding.cut.settings.passes, 4);
        assert_eq!(binding.cut.origin, ProfileOrigin::Custom);
    }

    #[test]
    fn engrave_cells_keep_one_pass_and_fill_settings() {
        let grid = MaterialTestGrid {
            operation: TestOperation::Fill,
            base: ProcessSettings {
                passes: 3,
                ..LABEL_SETTINGS
            },
            ..Default::default()
        };
        let layout = grid.layout(&font()).unwrap();
        let binding = grid.cell_assignment(1, layout.cells[0].settings).unwrap();
        assert_eq!(binding.active_operation, VectorOperation::Fill);
        assert_eq!(binding.fill.settings.power_percent, 10.);
        assert_eq!(binding.fill.settings.speed_mm_s, 300.);
        assert_eq!(binding.fill.settings.passes, 1);
        binding.validate().unwrap();
        let label = MaterialTestGrid::label_assignment(2);
        assert_eq!(label.active_operation, VectorOperation::Score);
        assert_eq!(label.score.settings, LABEL_SETTINGS);
    }

    #[test]
    fn focus_test_steps_the_offset_in_tenths_of_a_millimetre() {
        let grid = MaterialTestGrid {
            title: "Focus test".into(),
            columns: TestAxis {
                parameter: TestParameter::Focus,
                min: -2.,
                max: 2.,
                count: 9,
                spacing_mm: 2.,
            },
            rows: TestAxis {
                parameter: TestParameter::Power,
                min: 30.,
                max: 30.,
                count: 1,
                spacing_mm: 2.,
            },
            ..Default::default()
        };
        let layout = grid.layout(&font()).unwrap();
        let offsets: Vec<_> = layout
            .cells
            .iter()
            .map(|c| c.settings.cut_options.focus_offset_mm)
            .collect();
        assert_eq!(offsets, [-2., -1.5, -1., -0.5, 0., 0.5, 1., 1.5, 2.]);
        let texts: Vec<_> = layout.labels.iter().map(|(s, _)| s.text.as_str()).collect();
        assert_eq!(
            texts[1..11],
            [
                "Focus offset (mm)",
                "-2",
                "-1.5",
                "-1",
                "-0.5",
                "0",
                "0.5",
                "1",
                "1.5",
                "2"
            ]
        );
        let binding = grid.cell_assignment(1, layout.cells[1].settings).unwrap();
        assert_eq!(binding.score.settings.cut_options.focus_offset_mm, -1.5);
        binding.validate().unwrap();
        let thirds = TestAxis {
            min: -1.,
            max: 0.,
            count: 4,
            ..grid.columns
        };
        assert_eq!(thirds.values(), [-1., -0.7, -0.3, 0.]);
    }

    #[test]
    fn bitmap_cells_are_black_images_with_their_own_engrave_settings() {
        let grid = MaterialTestGrid {
            operation: TestOperation::Bitmap,
            rows: TestAxis {
                parameter: TestParameter::Passes,
                min: 1.,
                max: 2.,
                count: 2,
                spacing_mm: 2.,
            },
            ..Default::default()
        };
        let layout = grid.layout(&font()).unwrap();
        assert_eq!(layout.cells.len(), 10);
        let cell = &layout.cells[6];
        let Shape::Bitmap { asset, engrave, .. } = &cell.shape else {
            panic!("{:?}", cell.shape);
        };
        assert_eq!((engrave.power_percent, engrave.passes), (33., 1));
        assert_eq!(engrave.speed_mm_s, LABEL_SETTINGS.speed_mm_s);
        assert!(
            asset
                .asset()
                .unwrap()
                .rgba_bytes()
                .chunks(4)
                .all(|p| p == [0, 0, 0, 255])
        );
        let (x, y, w, h) = cell.shape.bounds();
        assert!((x - 17.).abs() < 1e-9 && (y - 13.49).abs() < 1e-9);
        assert!((w - CELL_WIDTH_MM).abs() < 1e-9 && (h - CELL_HEIGHT_MM).abs() < 1e-9);
        assert_eq!(grid.cell_assignment(1, cell.settings), None);
    }

    #[test]
    fn single_value_axes_use_the_minimum() {
        let axis = TestAxis {
            count: 1,
            ..MaterialTestGrid::default().columns
        };
        assert_eq!(axis.values(), [10.]);
    }

    #[test]
    fn out_of_range_parameters_are_refused_in_plain_words() {
        let refuse = |edit: &dyn Fn(&mut MaterialTestGrid)| {
            let mut grid = MaterialTestGrid::default();
            edit(&mut grid);
            grid.layout(&font()).unwrap_err().to_string()
        };
        assert_eq!(
            refuse(&|g| g.columns.max = 120.),
            "Power (%) must be between 0 and 100 %"
        );
        assert_eq!(
            refuse(&|g| g.rows.min = 0.),
            "Speed (mm/s) must be between 1 and 400 mm/s"
        );
        assert_eq!(
            refuse(&|g| g.columns.count = 21),
            "Columns must be between 1 and 20"
        );
        assert_eq!(
            refuse(&|g| g.rows.count = 0),
            "Rows must be between 1 and 20"
        );
        assert_eq!(
            refuse(&|g| g.rows.spacing_mm = -1.),
            "Rows spacing must be between 0 and 50 mm"
        );
        assert_eq!(
            refuse(&|g| g.rows.parameter = TestParameter::Power),
            "Choose different parameters for the columns and rows"
        );
        assert_eq!(
            refuse(&|g| (g.columns.min, g.columns.max) = (90., 20.)),
            "The minimum Power (%) is above the maximum"
        );
        assert_eq!(
            refuse(&|g| {
                g.operation = TestOperation::Fill;
                g.columns.min = 0.;
            }),
            "Power (%) must be between 1 and 100 %"
        );
        assert_eq!(
            refuse(&|g| {
                g.operation = TestOperation::Fill;
                g.rows.parameter = TestParameter::Passes;
            }),
            "Engrave tests use one pass; choose Power or Speed"
        );
        assert_eq!(
            refuse(&|g| {
                g.rows = TestAxis {
                    parameter: TestParameter::Passes,
                    min: 1.,
                    max: 11.,
                    count: 3,
                    spacing_mm: 2.,
                }
            }),
            "Passes must be between 1 and 10"
        );
        assert_eq!(
            refuse(&|g| {
                g.columns.parameter = TestParameter::Focus;
                (g.columns.min, g.columns.max) = (-13., 0.);
            }),
            "Focus offset (mm) must be between -12 and 12 mm"
        );
        assert_eq!(
            refuse(&|g| {
                g.operation = TestOperation::Fill;
                g.rows.parameter = TestParameter::Focus;
            }),
            "Engrave and Bitmap tests can't change the focus; use Score or Cut"
        );
        assert_eq!(
            refuse(&|g| g.title = "x".repeat(101)),
            "The title is longer than 100 characters"
        );
    }
}
