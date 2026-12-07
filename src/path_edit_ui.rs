//! The selection toolbar's compound path button beside Combine: Compound
//! joins two or more shapes, Release splits a compound path into its contours.
use super::*;

impl Studio {
    /// `make_compound` or `release_compound`, whichever fits the selection.
    pub(crate) fn compound_action(&self) -> Option<&'static str> {
        if self.scene != Scene::Editor || self.composition_blocker().is_some() {
            return None;
        }
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let compound = self.document.shapes.iter().any(|shape| {
            ids.contains(&shape.id())
                && matches!(shape, Shape::Outline { outline, .. } if outline.contours.len() > 1)
        });
        match ids.len() {
            1 if compound => Some("release_compound"),
            n if n >= 2 => Some("make_compound"),
            _ => None,
        }
    }
    pub(crate) fn compound_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let action = self.compound_action();
        let (label, hint) = match action {
            Some("release_compound") => (
                "Release",
                "Split the compound path into one path per contour",
            ),
            _ => (
                "Compound",
                "Join the shapes into one compound path; shapes inside others become holes",
            ),
        };
        div()
            .id("object-Compound")
            .debug_selector(|| "object-Compound".into())
            .px(px(8.))
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .rounded(px(4.))
            .text_size(px(10.))
            .text_color(rgb(if action.is_some() {
                palette().text
            } else {
                palette().text_muted
            }))
            .child(label)
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                this.hover_hint = (*on).then_some(hint);
                cx.notify();
            }))
            .when_some(action, |el, action| {
                el.cursor_pointer()
                    .hover(|el| el.bg(rgb(palette().window)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dispatch_selection(
                            action,
                            json!({
                                "targets": this.selection.observed.targets,
                                "expected_selection_epoch": this.selection.observed.epoch,
                            }),
                            Transition::Composed,
                        );
                        cx.notify();
                    }))
            })
    }
}
