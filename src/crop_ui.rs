//! Crop image (Studio's Crop) and Make / Release clipping mask (Studio's
//! Mask). Crop is a small panel over the canvas with the crop rectangle in
//! the image's pixels and a ratio; the canvas outlines what will be kept.
//! Confirm sends `crop_bitmap` under the panel's selection guard.
use super::*;
use lasercraft::raster::{CropRatio, PixelRect};

pub(super) struct CropDialog {
    pub bitmap: u64,
    selection_epoch: u64,
    ratio: CropRatio,
    /// Left, top, width and height in the image's pixels.
    fields: Vec<Entity<InputState>>,
    _redraw: Vec<Subscription>,
}

const CROP_FIELDS: [(&str, &str); 4] = [
    ("Left px", "crop-x"),
    ("Top px", "crop-y"),
    ("Width px", "crop-width"),
    ("Height px", "crop-height"),
];

impl Studio {
    pub(super) fn open_crop_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Bitmap { id, asset, .. } if *id == self.selected => {
                Some([asset.info.pixel_width, asset.info.pixel_height])
            }
            _ => None,
        });
        let (Some([width, height]), true) = (size, self.trace_enabled()) else {
            self.message = Notice::info("Select one image first");
            return;
        };
        let fields: Vec<_> = [0, 0, width, height]
            .into_iter()
            .map(|value| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .validate(|value, _| value.chars().all(|c| c.is_ascii_digit()))
                        .default_value(value.to_string())
                })
            })
            .collect();
        let redraw = fields
            .iter()
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        self.crop_dialog = Some(CropDialog {
            bitmap: self.selected,
            selection_epoch: self.selection.observed.epoch,
            ratio: CropRatio::Free,
            fields,
            _redraw: redraw,
        });
    }

    /// The rectangle the open panel keeps, ratio applied, if every field reads.
    fn crop_rect(&self, cx: &App) -> Option<PixelRect> {
        let dialog = self.crop_dialog.as_ref()?;
        let [x, y, width, height] = <[u32; 4]>::try_from(
            dialog
                .fields
                .iter()
                .map(|field| field.read(cx).value().trim().parse().ok())
                .collect::<Option<Vec<u32>>>()?,
        )
        .ok()?;
        (width > 0 && height > 0).then(|| {
            dialog.ratio.fit(PixelRect {
                x,
                y,
                width,
                height,
            })
        })
    }

    /// The kept rectangle's outline on the canvas.
    pub(super) fn crop_preview(&self, cx: &App) -> Option<geometry::Outline> {
        let dialog = self.crop_dialog.as_ref()?;
        let rect = self.crop_rect(cx)?;
        let transform = self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Bitmap { id, transform, .. } if *id == dialog.bitmap => Some(*transform),
            _ => None,
        })?;
        let (x0, y0) = (f64::from(rect.x), f64::from(rect.y));
        let (x1, y1) = (x0 + f64::from(rect.width), y0 + f64::from(rect.height));
        let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
            .into_iter()
            .map(|(x, y)| transform.apply(lasercraft::model::Point { x, y }).ok())
            .collect::<Option<Vec<_>>>()?;
        let (mut min, mut max) = (
            (f64::INFINITY, f64::INFINITY),
            (f64::NEG_INFINITY, f64::NEG_INFINITY),
        );
        for p in &corners {
            (min.0, min.1) = (min.0.min(p.x), min.1.min(p.y));
            (max.0, max.1) = (max.0.max(p.x), max.1.max(p.y));
        }
        Some(geometry::Outline {
            image: None,
            // Id 0 is never a shape, so the outline draws unselected.
            id: 0,
            filled: false,
            contours: vec![corners],
            bounds: (min.0, min.1, max.0 - min.0, max.1 - min.1),
        })
    }

    fn confirm_crop(&mut self, cx: &App) {
        let Some(rect) = self.crop_rect(cx) else {
            self.message =
                Notice::info("Enter whole numbers of pixels, with a width and height above 0");
            return;
        };
        let Some(dialog) = self.crop_dialog.take() else {
            return;
        };
        self.dispatch_selection(
            "crop_bitmap",
            json!({
                "id": dialog.bitmap,
                "rect": rect,
                "expected_selection_epoch": dialog.selection_epoch,
            }),
            Transition::Composed,
        );
        if self.message.is_empty() {
            self.message = Notice::done("Image cropped");
        }
    }

    /// The selected shapes and whether any of them is in a clipping mask.
    fn clip_selection(&self) -> Option<(Vec<u64>, bool)> {
        if self.scene != Scene::Editor || self.composition_blocker().is_some() {
            return None;
        }
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let masked = ids
            .iter()
            .any(|id| self.document.clip_mask_of(*id).is_some());
        Some((ids, masked))
    }
    pub(super) fn make_clip_mask_enabled(&self) -> bool {
        self.clip_selection().is_some_and(|(ids, masked)| {
            ids.len() >= 2
                && !masked
                && self
                    .document
                    .shapes
                    .iter()
                    .any(|s| ids.contains(&s.id()) && !matches!(s, Shape::Bitmap { .. }))
        })
    }
    pub(super) fn release_clip_mask_enabled(&self) -> bool {
        self.clip_selection().is_some_and(|(_, masked)| masked)
    }
    /// Make (the front-most selected shape clips the rest) or release a mask.
    pub(super) fn clip_mask_action(&mut self, make: bool) {
        let enabled = if make {
            self.make_clip_mask_enabled()
        } else {
            self.release_clip_mask_enabled()
        };
        if !enabled {
            self.message = if make {
                Notice::info(
                    "Select a closed shape in front of the images or shapes it should clip",
                )
            } else {
                Notice::info("Select a clipping mask or an object it clips")
            };
            return;
        }
        self.dispatch_selection(
            if make {
                "make_clipping_mask"
            } else {
                "release_clipping_mask"
            },
            json!({
                "targets": self.selection.observed.targets,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
            Transition::Composed,
        );
    }

    pub(super) fn crop_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.crop_dialog.as_ref().expect("open crop dialog");
        let button = |name: SharedString, label: &'static str, chosen: bool| {
            div()
                .id(name.clone())
                .debug_selector(move || name.to_string())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .cursor_pointer()
                .when(chosen, |button| {
                    button
                        .bg(rgb(palette().accent_soft))
                        .border_color(rgb(palette().accent))
                })
                .child(label)
        };
        let mut panel = div()
            .id("crop-panel")
            .debug_selector(|| "crop-panel".into())
            .absolute()
            .top(px(30.))
            .left(px(40.))
            .w(px(250.))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(7.))
            .text_size(px(11.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child("Crop image")
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child("Keeps the outlined part of the image. Undo brings back the rest."),
            );
        for ((label, name), field) in CROP_FIELDS.iter().zip(&dialog.fields) {
            let name = *name;
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(*label)
                    .child(
                        div()
                            .id(name)
                            .debug_selector(move || name.into())
                            .w(px(80.))
                            .child(Input::new(field)),
                    ),
            );
        }
        let mut ratios = div().flex().gap(px(4.));
        for ratio in CropRatio::ALL {
            ratios = ratios.child(
                button(
                    format!("crop-ratio-{}", ratio.label()).into(),
                    ratio.label(),
                    dialog.ratio == ratio,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(dialog) = &mut this.crop_dialog {
                        dialog.ratio = ratio;
                    }
                    cx.notify();
                })),
            );
        }
        let kept = self.crop_rect(cx);
        panel
            .child(ratios)
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(kept.map_or_else(
                        || "Enter whole numbers of pixels".to_owned(),
                        |r| format!("Keeps {} × {} px", r.width, r.height),
                    )),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(4.))
                    .child(
                        button("crop-cancel".into(), "Cancel", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.crop_dialog = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("crop-confirm".into(), "Crop", kept.is_some()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.confirm_crop(cx);
                                cx.notify();
                            }),
                        ),
                    ),
            )
    }
}
