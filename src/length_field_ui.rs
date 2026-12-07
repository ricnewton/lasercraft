//! A text field for one length, shown and typed in the display unit (mm or
//! inches). Geometry stays in millimetres: the field converts only what it
//! shows and what is typed, with `DisplayUnits::format_length` and
//! `DisplayUnits::parse_length`.
use super::*;
use std::{cell::Cell, rc::Rc};

pub(super) struct LengthField {
    pub input: Entity<InputState>,
    /// The length (mm) and unit the field last showed.
    shown: Rc<Cell<Option<(f64, DisplayUnits)>>>,
    _subscription: Subscription,
}

impl LengthField {
    /// `commit` gets the length in millimetres (`None` when the text is not a
    /// plain number) and the text, on Enter and blur, or on every change when
    /// `live` (for a dialog setting that changes nothing until Confirm). Text
    /// still as shown commits the exact length it shows, so a rounded inch
    /// value never changes the length by itself.
    pub fn new(
        live: bool,
        commit: fn(&mut Studio, Option<f64>, &str),
        window: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).validate(|text, _| accept_native_draft(text)));
        let shown: Rc<Cell<Option<(f64, DisplayUnits)>>> = Rc::default();
        let last = Rc::clone(&shown);
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |this: &mut Studio, input, event, _, cx| {
                let commits = match event {
                    InputEvent::Change => live,
                    InputEvent::PressEnter { .. } | InputEvent::Blur => true,
                    _ => false,
                };
                if commits {
                    let text = input.read(cx).value().to_string();
                    let mm = match last.get() {
                        Some((mm, units)) if units.format_length(mm) == text.trim() => Some(mm),
                        _ => this.display_units.parse_length(&text),
                    };
                    commit(this, mm, &text);
                    cx.notify();
                }
            },
        );
        Self {
            input,
            shown,
            _subscription: subscription,
        }
    }

    /// Shows `mm` in `units` when either differs from what the field last
    /// showed, so typed text stays until the value or the unit changes.
    pub fn show(
        &mut self,
        mm: Option<f64>,
        units: DisplayUnits,
        window: &mut Window,
        cx: &mut App,
    ) {
        let shown = mm.map(|mm| (mm, units));
        if shown != self.shown.get() {
            self.shown.set(shown);
            let text = shown.map_or_else(String::new, |(mm, units)| units.format_length(mm));
            self.input
                .update(cx, |state, cx| state.set_value(text, window, cx));
        }
    }

    /// Records `mm` as shown without replacing the typed text.
    pub fn typed(&mut self, mm: f64, units: DisplayUnits) {
        self.shown.set(Some((mm, units)));
    }

    /// Shows the value again on the next `show`, even if it is unchanged.
    pub fn forget(&mut self) {
        self.shown.set(None);
    }
}
