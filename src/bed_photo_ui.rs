//! Bed photo: a photo of the bed under the artwork for placing designs on
//! scrap. The panel by the zoom controls adds, marks, shows and removes it
//! through the bed photo commands; marking is a window over the canvas where
//! the user clicks the work area's four corners on the photo. Pictures are
//! made off the GUI thread, once per photo and marking.
use super::*;
use lasercraft::app_preferences::BedPhotoCorners;
use lasercraft::bed_photo::BedRect;
use lasercraft::model::Point as BedPoint;
use std::cell::Cell;
use std::rc::Rc;

/// Opacity choices, in percent.
const OPACITIES: [u8; 4] = [25, 50, 75, 100];
/// The largest the photo shows while marking.
const MARK_W: f32 = 640.;
const MARK_H: f32 = 400.;
const CORNER_NAMES: [&str; 4] = ["top-left", "top-right", "bottom-right", "bottom-left"];

/// What a straightened picture is made from.
#[derive(Clone, PartialEq)]
struct Source {
    sha256: String,
    corners: [BedPoint; 4],
    area: BedRect,
    bed: (f64, f64),
}

#[derive(Default)]
pub(super) struct BedPhotoView {
    /// The straightened picture and what it was made from; `None` while it
    /// is being made.
    straightened: Option<(Source, Option<Arc<RenderImage>>)>,
    /// The photo as taken, for marking, by its hash.
    photo: Option<(String, Option<Arc<RenderImage>>)>,
    pub panel_open: bool,
    /// Corners clicked so far while marking, in photo pixels.
    pub marking: Option<Vec<BedPoint>>,
    /// Where the photo shows while marking: its window origin and scale.
    pub marker_place: Rc<Cell<(f32, f32, f32)>>,
    /// The corners last marked in this session; the saved preference
    /// covers earlier sessions.
    last_corners: Option<BedPhotoCorners>,
    /// The corners last sent to be saved: a failed save is not retried on
    /// every render, only when the corners change again.
    save_attempted: Option<BedPhotoCorners>,
    /// The phone upload page while it waits for a photo.
    pub phone: Option<PhoneCode>,
    /// A photo is being taken with this computer's camera.
    pub camera_busy: bool,
}

/// A waiting phone upload page and its QR code's modules.
pub(super) struct PhoneCode {
    pub upload: phone_photo::PhoneUpload,
    side: usize,
    dark: Vec<bool>,
}

impl BedPhotoView {
    #[cfg(test)]
    pub fn straightened_ready(&self) -> bool {
        self.straightened
            .as_ref()
            .is_some_and(|(_, image)| image.is_some())
    }
}

fn render_in_background(
    cx: &mut Context<Studio>,
    make: impl FnOnce() -> Option<Arc<RenderImage>> + Send + 'static,
    done: impl FnOnce(&mut Studio, Option<Arc<RenderImage>>) + 'static,
) {
    let task = cx.background_executor().spawn(async move { make() });
    cx.spawn(async move |view, cx| {
        let image = task.await;
        let _ = view.update(cx, |studio, cx| {
            done(studio, image);
            cx.notify();
        });
    })
    .detach();
}

impl Studio {
    /// Start making the pictures the current document and marking need.
    pub(super) fn sync_bed_photo(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.document.bed_photo.clone() else {
            self.bed_photo.straightened = None;
            self.bed_photo.photo = None;
            self.bed_photo.marking = None;
            return;
        };
        // Remember the marked corners as an app preference, so a photo from
        // the same spot is placed without marking, even after a restart.
        if let Some(corners) = photo.corners {
            let marked = Some(BedPhotoCorners {
                pixel_width: photo.asset.info.pixel_width,
                pixel_height: photo.asset.info.pixel_height,
                bed_width_mm: self.document.width_mm,
                bed_height_mm: self.document.height_mm,
                corners,
                area: photo.area,
            });
            self.bed_photo.last_corners = marked;
            let (available, saved) = {
                let editor = self.handle.editor();
                (
                    editor.preferences.persistence_available,
                    editor.preferences.bed_photo_corners,
                )
            };
            if available
                && marked != saved
                && marked != self.bed_photo.save_attempted
                && !self.preference_busy
            {
                self.bed_photo.save_attempted = marked;
                self.save_preference(
                    "set_bed_photo_corners",
                    json!({"bed_photo_corners": marked}),
                    "",
                    cx,
                );
            }
        }
        let source = photo.corners.map(|corners| Source {
            sha256: photo.asset.info.sha256.clone(),
            corners,
            area: photo.area,
            bed: (self.document.width_mm, self.document.height_mm),
        });
        if source.as_ref() != self.bed_photo.straightened.as_ref().map(|(s, _)| s) {
            self.bed_photo.straightened = source.clone().map(|source| (source, None));
            if let Some(source) = source {
                let photo = photo.clone();
                let (w, h) = source.bed;
                render_in_background(
                    cx,
                    move || {
                        let (w, h, rgba) = photo.straightened(w, h).ok()?;
                        geometry::render_rgba(w, h, &rgba)
                    },
                    move |studio, image| {
                        if let Some((current, slot)) = &mut studio.bed_photo.straightened
                            && *current == source
                        {
                            *slot = image;
                        }
                    },
                );
            }
        }
        let sha256 = &photo.asset.info.sha256;
        if self.bed_photo.marking.is_some()
            && self.bed_photo.photo.as_ref().map(|(s, _)| s) != Some(sha256)
        {
            self.bed_photo.photo = Some((sha256.clone(), None));
            // A new photo needs its corners marked afresh.
            self.bed_photo.marking = Some(Vec::new());
            let wanted = sha256.clone();
            render_in_background(
                cx,
                move || {
                    let info = &photo.asset.info;
                    let source = photo.asset.asset().ok()?;
                    geometry::render_rgba(info.pixel_width, info.pixel_height, source.rgba_bytes())
                },
                move |studio, image| {
                    if let Some((current, slot)) = &mut studio.bed_photo.photo
                        && *current == wanted
                    {
                        *slot = image;
                    }
                },
            );
        }
    }

    /// The straightened photo under the artwork, when it shows.
    pub(super) fn bed_photo_layer(&self, viewport: Viewport) -> Option<Div> {
        let photo = self.document.bed_photo.as_ref().filter(|p| !p.hidden)?;
        let image = self.bed_photo.straightened.as_ref()?.1.clone()?;
        let (w, h) = (
            viewport.x(self.document.width_mm),
            viewport.y(self.document.height_mm),
        );
        Some(
            div()
                .absolute()
                .inset_0()
                .opacity(photo.opacity as f32)
                .debug_selector(|| "bed-photo-layer".into())
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let _ = window.paint_image(
                                bounds,
                                Bounds::new(bounds.origin, size(px(w), px(h))),
                                Corners::default(),
                                image.clone(),
                                0,
                                false,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
    }

    pub(super) fn bed_photo_command(
        &mut self,
        action: &str,
        arguments: serde_json::Value,
        done: &'static str,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.message = Notice::error(error.message);
                return;
            }
        };
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, move |studio, reply| {
            studio.refresh();
            studio.message = if reply.ok {
                Notice::done(done)
            } else {
                Notice::error(
                    reply
                        .error
                        .unwrap_or_else(|| "Bed photo change rejected".into()),
                )
            };
        });
    }

    pub(super) fn bed_photo_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.bed_photo.panel_open;
        div()
            .id("bed-photo-button")
            .debug_selector(|| "bed-photo-button".into())
            .h(px(32.))
            .px(px(6.))
            .flex()
            .items_center()
            .rounded(px(5.))
            .text_size(px(11.))
            .text_color(rgb(if on { palette().accent } else { palette().text }))
            .when(on, |button| button.bg(rgb(palette().accent_soft)))
            .cursor_pointer()
            .child("Bed photo")
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.hover_hint =
                    (*on).then_some("A photo of the bed under your design, to place it on scrap");
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.bed_photo.panel_open = !this.bed_photo.panel_open;
                cx.notify();
            }))
    }

    pub(super) fn bed_photo_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let photo = self.document.bed_photo.as_ref();
        let button = |name: &'static str, label: String, chosen: bool| {
            div()
                .id(name)
                .debug_selector(move || name.into())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(if chosen {
                    palette().accent
                } else {
                    palette().border
                }))
                .rounded(px(4.))
                .cursor_pointer()
                .when(chosen, |b| b.bg(rgb(palette().accent_soft)))
                .child(label)
        };
        let choose = button(
            "bed-photo-choose",
            if photo.is_some() {
                "Choose another photo…"
            } else {
                "Choose photo…"
            }
            .into(),
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.file_request(FileAction::ImportBedPhoto, cx);
            cx.notify();
        }));
        let sources = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(choose)
            .child(
                button(
                    "bed-photo-phone",
                    "From phone…".into(),
                    self.bed_photo.phone.is_some(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    match phone_photo::lan_address() {
                        Ok(ip) => this.start_phone_upload(ip, cx),
                        Err(_) => {
                            this.message = Notice::warning(
                                "This computer isn't on a network, so a phone can't reach it",
                            )
                        }
                    }
                    cx.notify();
                })),
            )
            .when(
                cfg!(all(target_os = "linux", feature = "camera")),
                |sources| {
                    sources.child(
                        button(
                            "bed-photo-camera",
                            if self.bed_photo.camera_busy {
                                "Taking photo…"
                            } else {
                                "From camera"
                            }
                            .into(),
                            self.bed_photo.camera_busy,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            #[cfg(all(target_os = "linux", feature = "camera"))]
                            this.take_camera_photo(crate::camera_photo::capture, cx);
                            #[cfg(not(all(target_os = "linux", feature = "camera")))]
                            let _ = this;
                            cx.notify();
                        })),
                    )
                },
            )
            .child(
                button("bed-photo-paste", "Paste".into(), false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.paste_bed_photo(cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                button("bed-photo-markers", "Add corner markers".into(), false)
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        this.hover_hint = (*on).then_some(
                            "Engrave these on scrap laid at the bed's corners: a photo showing \
                             all four places itself",
                        );
                        cx.notify();
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bed_photo_command(
                            "add_bed_markers",
                            json!({}),
                            "Corner markers added at the bed's corners, set to engrave. Lay \
                             scrap there and engrave them",
                        );
                        cx.notify();
                    })),
            );
        let phone = self.phone_code(cx);
        let mut panel = div()
            .id("bed-photo-panel")
            .debug_selector(|| "bed-photo-panel".into())
            .absolute()
            .bottom(px(CANVAS_STATUS_INSET + CANVAS_STATUS_HEIGHT + 6.))
            .right(px(12.))
            .w(px(260.))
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
            .drag_over::<ExternalPaths>(|style, _, _, _| style.border_color(rgb(palette().accent)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(path) = paths.paths().first() {
                    this.import_bed_photo_file(path.clone(), cx);
                }
                cx.notify();
            }))
            .child("Bed photo")
            .child(div().text_color(rgb(palette().text_muted)).child(
                "A photo of the bed shown under your design, to place it on scrap. \
                 It is only a picture: it is never cut or sent to the laser. \
                 You can also drop a photo here.",
            ));
        let Some(photo) = photo else {
            return panel.child(sources).children(phone);
        };
        if photo.corners.is_none() {
            panel = panel.child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child("Mark the bed's four corners to place the photo."),
            );
        }
        let mut opacities = div().flex().gap(px(4.)).items_center().child("Opacity");
        for percent in OPACITIES {
            let name: &'static str = match percent {
                25 => "bed-photo-opacity-25",
                50 => "bed-photo-opacity-50",
                75 => "bed-photo-opacity-75",
                _ => "bed-photo-opacity-100",
            };
            let chosen = (photo.opacity * 100.).round() as u8 == percent;
            opacities = opacities.child(button(name, format!("{percent}%"), chosen).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.bed_photo_command(
                        "set_bed_photo",
                        json!({"opacity": f64::from(percent) / 100.}),
                        "Bed photo opacity changed",
                    );
                    cx.notify();
                }),
            ));
        }
        let visible = !photo.hidden;
        panel
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(
                        button("bed-photo-mark", "Mark corners".into(), false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.bed_photo.marking = Some(Vec::new());
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        button(
                            "bed-photo-visible",
                            if visible { "Hide" } else { "Show" }.into(),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bed_photo_command(
                                "set_bed_photo",
                                json!({"visible": !visible}),
                                if visible {
                                    "Bed photo hidden"
                                } else {
                                    "Bed photo shown"
                                },
                            );
                            cx.notify();
                        })),
                    )
                    .child(button("bed-photo-remove", "Remove".into(), false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.bed_photo_command(
                                "clear_bed_photo",
                                json!({}),
                                "Bed photo removed",
                            );
                            cx.notify();
                        }),
                    )),
            )
            .child(opacities)
            .child(sources)
            .children(phone)
    }

    /// Serve the phone upload page on `ip` and show its QR code; the photo
    /// it receives is added as the bed photo.
    pub(super) fn start_phone_upload(&mut self, ip: std::net::IpAddr, cx: &mut Context<Self>) {
        let (upload, received) =
            match phone_photo::start(ip, phone_photo::MAX_BYTES, phone_photo::LIFETIME) {
                Ok(started) => started,
                Err(error) => {
                    self.message = Notice::error(format!("Couldn't open the phone page: {error}"));
                    return;
                }
            };
        let spec = lasercraft::code::CodeSpec {
            kind: lasercraft::code::CodeKind::Qr,
            data: upload.url.clone(),
            ec_level: Default::default(),
            invert: false,
        };
        let Ok((side, _, dark)) = spec.module_grid() else {
            return;
        };
        let url = upload.url.clone();
        self.bed_photo.phone = Some(PhoneCode { upload, side, dark });
        self.message = Notice::info("Scan the code with your phone's camera to take the bed photo");
        cx.spawn(async move |view, cx| {
            let photo = received.await.ok();
            let _ = view.update(cx, |studio, cx| {
                // A stopped or restarted page's result is not wanted.
                if studio.bed_photo.phone.as_ref().map(|p| &p.upload.url) != Some(&url) {
                    return;
                }
                studio.bed_photo.phone = None;
                match photo {
                    Some(bytes) => studio.import_bed_photo_bytes(&bytes, cx),
                    None => {
                        studio.message = Notice::info(
                            "The phone page closed after 5 minutes; open it again to send a photo",
                        )
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The phone page's QR code and address, while it waits.
    fn phone_code(&self, cx: &mut Context<Self>) -> Option<Div> {
        let phone = self.bed_photo.phone.as_ref()?;
        let (side, dark) = (phone.side, phone.dark.clone());
        let quiet = 4;
        let module = (200. / (side + 2 * quiet) as f32).floor().max(2.);
        let extent = module * (side + 2 * quiet) as f32;
        Some(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .debug_selector(|| "bed-photo-qr".into())
                        .w(px(extent))
                        .h(px(extent))
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, window, _| {
                                    window.paint_quad(fill(bounds, rgb(0xffffff)));
                                    for (i, _) in dark.iter().enumerate().filter(|(_, d)| **d) {
                                        let (x, y) =
                                            ((i % side + quiet) as f32, (i / side + quiet) as f32);
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(
                                                    bounds.origin.x + px(x * module),
                                                    bounds.origin.y + px(y * module),
                                                ),
                                                size(px(module), px(module)),
                                            ),
                                            rgb(0x000000),
                                        ));
                                    }
                                },
                            )
                            .size_full(),
                        ),
                )
                .child(div().text_color(rgb(palette().text_muted)).child(
                    "Scan with your phone's camera, then take the photo. \
                     The phone must be on the same network.",
                ))
                .child(div().text_size(px(10.)).child(phone.upload.url.clone()))
                .child(
                    div()
                        .id("bed-photo-phone-stop")
                        .debug_selector(|| "bed-photo-phone-stop".into())
                        .px(px(6.))
                        .py(px(3.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .child("Stop")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bed_photo.phone = None;
                            cx.notify();
                        })),
                ),
        )
    }

    /// Add a photo from the clipboard: an image, or a copied file.
    fn paste_bed_photo(&mut self, cx: &mut Context<Self>) {
        for entry in cx.read_from_clipboard().iter().flat_map(|i| i.entries()) {
            match entry {
                ClipboardEntry::Image(image) => {
                    let bytes = image.bytes.clone();
                    return self.import_bed_photo_bytes(&bytes, cx);
                }
                ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => {
                    return self.import_bed_photo_file(paths.paths()[0].clone(), cx);
                }
                _ => {}
            }
        }
        self.message = Notice::info("Copy a photo first, then paste it here");
    }

    /// Add a received photo through the same import as a chosen file.
    /// Take a photo with `capture` off the UI thread and add it as the bed
    /// photo; one at a time.
    #[cfg_attr(
        not(any(all(target_os = "linux", feature = "camera"), test)),
        allow(dead_code)
    )]
    pub(super) fn take_camera_photo(
        &mut self,
        capture: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.bed_photo.camera_busy {
            return;
        }
        self.bed_photo.camera_busy = true;
        self.message = Notice::progress("Taking a photo with the camera…");
        let document = self.metadata.document_id.clone();
        let task = cx.background_executor().spawn(async move { capture() });
        cx.spawn(async move |view, cx| {
            let photo = task.await;
            let _ = view.update(cx, |studio, cx| {
                studio.bed_photo.camera_busy = false;
                // A photo taken for another project is not wanted here.
                if studio.metadata.document_id != document {
                    studio.message = Notice::warning("Project changed; camera photo not added");
                } else {
                    match photo {
                        Ok(bytes) => studio.import_bed_photo_bytes(&bytes, cx),
                        Err(reason) => studio.message = Notice::warning(reason),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_bed_photo_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let extension = match image::guess_format(bytes) {
            Ok(image::ImageFormat::Png) => "png",
            Ok(image::ImageFormat::Jpeg) => "jpg",
            Ok(image::ImageFormat::WebP) => "webp",
            _ => {
                self.message = Notice::info("Use a PNG, JPEG or WebP photo");
                return;
            }
        };
        let path = std::env::temp_dir().join(format!(
            "lasercraft-bed-photo-{}.{extension}",
            std::process::id()
        ));
        if let Err(error) = std::fs::write(&path, bytes) {
            self.message = Notice::error(format!("Couldn't keep the photo: {error}"));
            return;
        }
        self.import_bed_photo_file(path, cx);
    }

    fn import_bed_photo_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let guard = self.guard();
        self.accept_file_choice(FileAction::ImportBedPhoto, guard, Some(path), cx);
    }

    /// After a new photo is added (`reply` is the import's): it is placed by
    /// its corner markers when they show, else at the last marked corners
    /// when it comes from the same spot, else marking starts. Returns the notice.
    pub(super) fn place_new_bed_photo(&mut self, reply: Option<&serde_json::Value>) -> Notice {
        const REUSED: &str =
            "Bed photo added at your last corners. If it looks off, use Mark corners";
        let Some(photo) = self.document.bed_photo.as_ref() else {
            return Notice::info("Bed photo added");
        };
        if reply.is_some_and(|r| r["found_markers"] == true) {
            return Notice::done(
                "Bed photo placed by its corner markers. If it looks off, use Mark corners",
            );
        }
        if photo.corners.is_some() {
            return Notice::done(REUSED);
        }
        let info = &photo.asset.info;
        let (bed_width, bed_height) = (self.document.width_mm, self.document.height_mm);
        let last =
            self.bed_photo
                .last_corners
                .or(self.handle.editor().preferences.bed_photo_corners);
        match last {
            Some(last)
                if (last.pixel_width, last.pixel_height)
                    == (info.pixel_width, info.pixel_height)
                    && (last.bed_width_mm, last.bed_height_mm) == (bed_width, bed_height) =>
            {
                self.bed_photo_command(
                    "set_bed_photo",
                    json!({"corners": last.corners, "area": last.area}),
                    REUSED,
                );
                Notice::done(REUSED)
            }
            _ => {
                self.bed_photo.marking = Some(Vec::new());
                Notice::info(
                    "No corner markers found in the photo; click the bed's four corners on it",
                )
            }
        }
    }

    /// A click on the photo while marking, at a window position.
    pub(super) fn bed_photo_mark_click(&mut self, at: (f32, f32)) {
        let Some(photo) = self.document.bed_photo.as_ref() else {
            return;
        };
        let (x0, y0, scale) = self.bed_photo.marker_place.get();
        let Some(marks) = self.bed_photo.marking.as_mut() else {
            return;
        };
        if marks.len() >= 4 || scale <= 0. {
            return;
        }
        marks.push(BedPoint {
            x: f64::from((at.0 - x0) / scale).clamp(0., f64::from(photo.asset.info.pixel_width)),
            y: f64::from((at.1 - y0) / scale).clamp(0., f64::from(photo.asset.info.pixel_height)),
        });
    }

    fn use_marked_corners(&mut self) {
        let Some(marks) = self.bed_photo.marking.take() else {
            return;
        };
        self.bed_photo_command(
            "set_bed_photo",
            json!({"corners": marks}),
            "Bed photo placed",
        );
    }

    /// The marking window: the photo as taken, the corners clicked so far
    /// and what to click next.
    pub(super) fn bed_photo_marker(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let marks = self.bed_photo.marking.clone()?;
        let info = &self.document.bed_photo.as_ref()?.asset.info;
        let (pw, ph) = (info.pixel_width as f32, info.pixel_height as f32);
        let scale = (MARK_W / pw).min(MARK_H / ph);
        let (w, h) = (pw * scale, ph * scale);
        let image = self.bed_photo.photo.as_ref().and_then(|(_, i)| i.clone());
        let place = self.bed_photo.marker_place.clone();
        let points = marks.clone();
        let prompt = match marks.len() {
            n @ 0..4 => format!(
                "Click the {} corner of the {} × {} mm work area ({} of 4)",
                CORNER_NAMES[n],
                self.document.width_mm,
                self.document.height_mm,
                n + 1
            ),
            _ => "Use these corners, or start over".into(),
        };
        let button = |name: &'static str, label: &'static str, enabled: bool| {
            div()
                .id(name)
                .debug_selector(move || name.into())
                .px(px(8.))
                .py(px(4.))
                .border_1()
                .border_color(rgb(if enabled {
                    palette().border
                } else {
                    palette().divider
                }))
                .text_color(rgb(if enabled {
                    palette().text
                } else {
                    palette().text_muted
                }))
                .rounded(px(4.))
                .cursor_pointer()
                .child(label)
        };
        let picture = div()
            .id("bed-photo-picture")
            .debug_selector(|| "bed-photo-picture".into())
            .relative()
            .w(px(w))
            .h(px(h))
            .bg(rgb(palette().raised))
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.bed_photo_mark_click((
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    ));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        place.set((
                            f32::from(bounds.origin.x),
                            f32::from(bounds.origin.y),
                            scale,
                        ));
                    },
                    move |bounds, _, window, _| {
                        if let Some(image) = &image {
                            let _ = window.paint_image(
                                bounds,
                                bounds,
                                Corners::default(),
                                image.clone(),
                                0,
                                false,
                            );
                        }
                        let at = |p: &BedPoint| {
                            point(
                                bounds.origin.x + px(p.x as f32 * scale),
                                bounds.origin.y + px(p.y as f32 * scale),
                            )
                        };
                        if points.len() >= 2 {
                            let mut path = PathBuilder::stroke(px(2.));
                            path.move_to(at(&points[0]));
                            for p in &points[1..] {
                                path.line_to(at(p));
                            }
                            if points.len() == 4 {
                                path.close();
                            }
                            if let Ok(path) = path.build() {
                                window.paint_path(path, rgb(0xff3b30));
                            }
                        }
                        for p in &points {
                            let c = at(p);
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(c.x - px(4.), c.y - px(4.)),
                                    size(px(8.), px(8.)),
                                ),
                                rgb(0xff3b30),
                            ));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        Some(
            div()
                .id("bed-photo-marker")
                .debug_selector(|| "bed-photo-marker".into())
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x1f232966))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .bg(rgb(palette().panel))
                        .rounded(px(7.))
                        .text_size(px(12.))
                        .child(
                            div()
                                .debug_selector(|| "bed-photo-prompt".into())
                                .child(prompt),
                        )
                        .child(picture)
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(6.))
                                .child(button("bed-photo-start-over", "Start over", true).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.bed_photo.marking = Some(Vec::new());
                                        cx.notify();
                                    }),
                                ))
                                .child(button("bed-photo-cancel", "Cancel", true).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.bed_photo.marking = None;
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    button("bed-photo-use", "Use these corners", marks.len() == 4)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.bed_photo.marking.as_ref().map(Vec::len)
                                                == Some(4)
                                            {
                                                this.use_marked_corners();
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                ),
        )
    }
}
