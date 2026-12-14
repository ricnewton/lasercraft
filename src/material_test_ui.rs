//! Material test dialog: edits a `MaterialTestGrid` and adds it with the
//! shared `create_material_test_grid` command. Layout and checks live in the
//! engine.
use super::*;
use lasercraft::material_test::{MaterialTestGrid, TestAxis, TestOperation, TestParameter};
use lasercraft::model::ProcessSettings;

const OPERATIONS: [(TestOperation, &str); 4] = [
    (TestOperation::Score, "Score"),
    (TestOperation::Fill, "Engrave"),
    (TestOperation::Cut, "Cut"),
    (TestOperation::Bitmap, "Bitmap"),
];
const PARAMETERS: [(TestParameter, &str); 4] = [
    (TestParameter::Power, "Power"),
    (TestParameter::Speed, "Speed"),
    (TestParameter::Passes, "Passes"),
    (TestParameter::Focus, "Focus"),
];
const AXIS_FIELDS: [&str; 4] = ["Min.", "Max.", "Count", "Spacing (mm)"];

pub(super) struct MaterialTestDialog {
    pub grid: MaterialTestGrid,
    /// Title, then min, max, count and spacing for columns and for rows.
    inputs: Vec<Entity<InputState>>,
    focus: FocusHandle,
    pub error: Option<String>,
    /// Create was sent and its reply hasn't arrived yet.
    pub pending: bool,
}

fn axis_values(axis: &TestAxis) -> [String; 4] {
    [
        axis.min.to_string(),
        axis.max.to_string(),
        axis.count.to_string(),
        axis.spacing_mm.to_string(),
    ]
}

fn title(operation: TestOperation) -> String {
    let name = OPERATIONS
        .iter()
        .find(|(op, _)| *op == operation)
        .unwrap()
        .1;
    format!("{name} test")
}

impl MaterialTestDialog {
    /// The grid as typed, or which field isn't a number.
    fn read(&self, cx: &App) -> Result<MaterialTestGrid, String> {
        let text = |index: usize| self.inputs[index].read(cx).value().trim().to_string();
        let number = |index: usize, axis: &str| {
            text(index).parse::<f64>().map_err(|_| {
                format!(
                    "Enter a number for {axis} {}",
                    AXIS_FIELDS[(index - 1) % 4].to_lowercase()
                )
            })
        };
        let axis = |start: usize, name: &str, axis: TestAxis| -> Result<TestAxis, String> {
            Ok(TestAxis {
                min: number(start, name)?,
                max: number(start + 1, name)?,
                count: text(start + 2)
                    .parse()
                    .map_err(|_| format!("{name} count must be between 1 and 20"))?,
                spacing_mm: number(start + 3, name)?,
                ..axis
            })
        };
        Ok(MaterialTestGrid {
            title: text(0),
            columns: axis(1, "columns", self.grid.columns)?,
            rows: axis(5, "rows", self.grid.rows)?,
            ..self.grid.clone()
        })
    }
}

impl Studio {
    /// Open the dialog; from the processing panel it starts from the
    /// selected object's operation and settings.
    pub(super) fn open_material_test(
        &mut self,
        from_selection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let mut grid = MaterialTestGrid::default();
        let selected = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()
        .and_then(|ids| ids.first().copied())
        .and_then(|id| self.document.vector_assignment(id).ok());
        if from_selection && let Some(binding) = selected {
            grid.operation = binding.active_operation.into();
            grid.base = match binding.active_operation {
                VectorOperation::Score | VectorOperation::Foil | VectorOperation::Info => {
                    binding.score.settings
                }
                VectorOperation::Cut => binding.cut.settings,
                VectorOperation::Fill => ProcessSettings {
                    power_percent: binding.fill.settings.power_percent,
                    speed_mm_s: binding.fill.settings.speed_mm_s,
                    passes: 1,
                    cut_options: lasercraft::model::CutOptions::OFF,
                },
            };
            grid.title = title(grid.operation);
        }
        let values = std::iter::once(grid.title.clone())
            .chain(axis_values(&grid.columns))
            .chain(axis_values(&grid.rows));
        let inputs = values
            .map(|value| {
                cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(value, window, cx);
                    state
                })
            })
            .collect();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.material_test = Some(MaterialTestDialog {
            grid,
            inputs,
            focus,
            error: None,
            pending: false,
        });
    }

    fn create_material_test(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.material_test.as_mut().filter(|d| !d.pending) else {
            return;
        };
        let grid = dialog
            .read(cx)
            .and_then(|grid| grid.validate().map(|_| grid).map_err(|e| e.to_string()));
        let grid = match grid {
            Ok(grid) => grid,
            Err(error) => {
                dialog.error = Some(error);
                return;
            }
        };
        if self.queued_selection.is_some() || self.queued_history.is_some() {
            dialog.error = Some("Wait for the current edit to finish, then Create again".into());
            return;
        }
        dialog.error = None;
        dialog.pending = true;
        // The reply may arrive later; `finish_material_test` closes the dialog.
        self.dispatch_selection(
            "create_material_test_grid",
            json!({"grid": grid, "expected_selection_epoch": self.selection.observed.epoch}),
            Transition::Composed,
        );
        let queued = self
            .queued_selection
            .as_ref()
            .is_some_and(|queued| queued.dialog_create());
        if !queued && let Some(dialog) = self.material_test.as_mut().filter(|d| d.pending) {
            dialog.pending = false;
            dialog.error = Some(std::mem::take(&mut self.message).text);
        }
    }

    /// Applies the create command's reply: `None` when it was cancelled.
    pub(super) fn finish_material_test(&mut self, ok: Option<bool>) {
        let Some(dialog) = self.material_test.as_mut().filter(|d| d.pending) else {
            return;
        };
        dialog.pending = false;
        match ok {
            Some(true) => {
                self.material_test = None;
                self.message =
                    Notice::done("Material test added; each cell keeps its own settings");
            }
            Some(false) => dialog.error = Some(std::mem::take(&mut self.message).text),
            None => {}
        }
    }

    fn material_test_choice(
        &self,
        id: String,
        label: &'static str,
        chosen: bool,
        cx: &mut Context<Self>,
        choose: impl Fn(&mut MaterialTestGrid) + 'static,
    ) -> impl IntoElement {
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .px(px(10.))
            .py(px(3.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(if chosen {
                palette().success
            } else {
                palette().border
            }))
            .cursor_pointer()
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(dialog) = this.material_test.as_mut() {
                    choose(&mut dialog.grid);
                    dialog.error = None;
                }
                cx.notify();
            }))
    }

    fn material_test_input(&self, index: usize, label: &'static str) -> impl IntoElement {
        let input = &self.material_test.as_ref().unwrap().inputs[index];
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .flex_1()
            .child(div().text_color(rgb(palette().text_muted)).child(label))
            .child(
                div()
                    .debug_selector(move || format!("material-test-field-{index}"))
                    .h(px(28.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .px(px(4.))
                    .child(Input::new(input)),
            )
    }

    fn material_test_axis(&self, rows: bool, cx: &mut Context<Self>) -> Div {
        let grid = &self.material_test.as_ref().unwrap().grid;
        let (name, axis) = if rows {
            ("Rows (Y)", grid.rows)
        } else {
            ("Columns (X)", grid.columns)
        };
        let mut choices = div().flex().gap(px(6.));
        for (parameter, label) in PARAMETERS {
            let id = format!(
                "material-test-{}-{label}",
                if rows { "rows" } else { "columns" }
            );
            choices = choices.child(self.material_test_choice(
                id,
                label,
                axis.parameter == parameter,
                cx,
                move |grid| {
                    let axis = if rows {
                        &mut grid.rows
                    } else {
                        &mut grid.columns
                    };
                    axis.parameter = parameter;
                },
            ));
        }
        let start = if rows { 5 } else { 1 };
        let mut fields = div().flex().gap(px(6.));
        for (offset, label) in AXIS_FIELDS.into_iter().enumerate() {
            fields = fields.child(self.material_test_input(start + offset, label));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().child(name))
            .child(choices)
            .child(fields)
    }

    pub(super) fn material_test_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.material_test.as_ref().unwrap();
        let mut operations = div().flex().gap(px(6.));
        for (operation, label) in OPERATIONS {
            operations = operations.child(self.material_test_choice(
                format!("material-test-operation-{label}"),
                label,
                dialog.grid.operation == operation,
                cx,
                move |grid| grid.operation = operation,
            ));
        }
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(14.))
                .py(px(5.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .cursor_pointer()
                .child(label)
        };
        let panel = div()
            .w(px(420.))
            .p(px(18.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(px(12.))
            .id("material-test-panel")
            .track_focus(&dialog.focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_size(px(14.)).child("Material test"))
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child("Adds a grid of cells, each with its own settings, and labels scored at 50 % and 150 mm/s. Undo removes it."),
            )
            .child(div().text_color(rgb(palette().text_muted)).child("Processing type"))
            .child(operations)
            .child(self.material_test_input(0, "Title"))
            .child(self.material_test_axis(false, cx))
            .child(self.material_test_axis(true, cx))
            .when_some(dialog.error.clone(), |panel, error| {
                panel.child(div().text_color(rgb(palette().danger)).child(error))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("material-test-cancel", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.material_test = None;
                            cx.notify();
                        },
                    )))
                    .child(if dialog.pending {
                        button("material-test-create", "Creating…").opacity(0.5)
                    } else {
                        button("material-test-create", "Create").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.create_material_test(cx);
                                cx.notify();
                            },
                        ))
                    }),
            );
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .id("material-test-backdrop")
            .capture_action::<InputEscape>(cx.listener(|this, _, _, cx| {
                this.material_test = None;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.material_test = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(panel)
    }
}
