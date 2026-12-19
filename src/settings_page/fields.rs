//! Short text fields in Settings validate and save input after a pause in
//! typing, on Enter, or when the field loses focus. Invalid input leaves the
//! setting unchanged and displays an error in a bubble below the field, over
//! what's below it, so nothing moves when the error comes or goes.

use std::time::Duration;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{SettingField, SettingItem};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::prefs::{self, Prefs};

/// The delay after the last keystroke before a field validates and saves
/// input. This avoids flagging "0." while you type 0.0.0.0 or saving 9, 90,
/// and 900 while you type 9000.
pub const TYPING_REST: Duration = Duration::from_millis(600);

/// Accessors and conversions for a preference entered as text.
pub struct TextKind<T> {
    pub get: fn(&Prefs) -> Option<T>,
    pub set: fn(&mut Prefs, Option<T>),
    /// The parser returns `None` for an empty field (the default). Otherwise
    /// it returns the value or a validation error.
    pub parse: fn(&str) -> Result<Option<T>, String>,
    pub show: fn(&T) -> String,
}

/// A setting typed as text.
pub struct TextSetting<T> {
    input: Entity<InputState>,
    error: Option<SharedString>,
    /// The last value displayed or saved. The field uses it to detect
    /// external changes such as a reset.
    seen: Option<T>,
    kind: TextKind<T>,
    /// The pending validation task runs after a pause in typing.
    pending: Option<Task<()>>,
}

impl<T: Clone + PartialEq + 'static> TextSetting<T> {
    /// Creates a field for the current preference with `placeholder` for the
    /// default. The containing view listens for input through [`subscribe`]
    /// and calls [`Self::follow`] when preferences change.
    pub fn new(kind: TextKind<T>, placeholder: &str, window: &mut Window, cx: &mut App) -> Self {
        let value = (kind.get)(prefs::get(cx));
        let text = value.as_ref().map(kind.show).unwrap_or_default();
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(text)
        });
        Self {
            input,
            error: None,
            seen: value,
            kind,
            pending: None,
        }
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Returns the validation error that prevented saving, if any.
    pub fn error(&self) -> Option<SharedString> {
        self.error.clone()
    }

    pub fn typed(&self, cx: &App) -> SharedString {
        self.input.read(cx).value()
    }

    /// Schedules validation after [`TYPING_REST`] without input. Clears any
    /// error as soon as the input is valid. `field` locates this setting on
    /// page `P`.
    fn changed<P: 'static>(&mut self, field: fn(&mut P) -> &mut Self, cx: &mut Context<P>) {
        let text = self.input.read(cx).value();
        if self.error.is_some() && (self.kind.parse)(&text).is_ok() {
            self.error = None;
            cx.notify();
        }
        self.pending = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(TYPING_REST).await;
            page.update(cx, |page, cx| {
                if field(page).check(cx) {
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Checks pending input immediately on Enter, loss of focus, or closing
    /// Settings. Saves valid input and keeps invalid text with an error.
    /// Returns whether the displayed error changed.
    pub fn commit(&mut self, cx: &mut App) -> bool {
        if self.pending.take().is_none() {
            return false;
        }
        self.check(cx)
    }

    fn check(&mut self, cx: &mut App) -> bool {
        let text = self.input.read(cx).value();
        let before = self.error.clone();
        match (self.kind.parse)(&text) {
            Ok(value) => {
                self.error = None;
                self.seen = value.clone();
                let set = self.kind.set;
                prefs::update(cx, |prefs| set(prefs, value));
            }
            Err(why) => self.error = Some(why.into()),
        }
        self.error != before
    }

    /// Updates the field when the setting changes elsewhere.
    pub fn follow(&mut self, window: &mut Window, cx: &mut App) {
        let value = (self.kind.get)(prefs::get(cx));
        if value != self.seen {
            let text = value.as_ref().map(self.kind.show).unwrap_or_default();
            self.seen = value;
            self.error = None;
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            self.pending = None;
        }
    }

    /// Builds a row with `title`, the field, and any validation error. Tests
    /// find the field by `id`. Reset restores the default.
    pub fn item(&self, title: &'static str, id: &'static str) -> SettingItem {
        let input = self.input.clone();
        let error = self.error.clone();
        let (get, set) = (self.kind.get, self.kind.set);
        SettingItem::new(
            title,
            SettingField::render(move |options, _, cx| {
                // Beside its title, or under it where the page is narrow.
                let beside = options.layout() == Axis::Horizontal;
                div()
                    .id(id)
                    .test_support()
                    .relative()
                    // The size of the other controls in Settings.
                    .child(Input::new(&input).w(rems(9.)))
                    .when_some(error.clone(), |this, error| {
                        this.child(error_bubble(format!("{id}-error"), error, beside, cx))
                    })
            })
            .on_reset(
                move |cx| get(prefs::get(cx)).is_some(),
                move |_, cx| prefs::update(cx, |prefs| set(prefs, None)),
            ),
        )
    }
}

/// Builds a bubble saying `error` below the field it's put in, over what's
/// below the field, so it comes and goes without moving anything. The field
/// is `relative`. The bubble lines up with the field's right edge where
/// `end`, else with its left.
pub fn error_bubble(
    id: impl Into<SharedString>,
    error: impl Into<SharedString>,
    end: bool,
    cx: &App,
) -> impl IntoElement {
    bubble(id, error, end, false, cx)
}

/// Builds an [`error_bubble`] above what it's put in, such as a dialog's
/// buttons.
pub fn error_bubble_above(
    id: impl Into<SharedString>,
    error: impl Into<SharedString>,
    end: bool,
    cx: &App,
) -> impl IntoElement {
    bubble(id, error, end, true, cx)
}

fn bubble(
    id: impl Into<SharedString>,
    error: impl Into<SharedString>,
    end: bool,
    above: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    // A box as wide as the widest bubble lets the bubble take the width of
    // its words, past the field's.
    deferred(
        h_flex()
            .absolute()
            .map(|this| {
                if above {
                    this.bottom_full().mb_1()
                } else {
                    this.top_full().mt_1()
                }
            })
            .w(rems(16.))
            .map(|this| {
                if end {
                    this.right_0().justify_end()
                } else {
                    this.left_0()
                }
            })
            .child(
                div()
                    .id(id.into())
                    .test_support()
                    // Wraps within the box rather than growing past it.
                    .min_w_0()
                    .max_w_full()
                    .px_2()
                    .py_1()
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .shadow_md()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(error.into()),
            ),
    )
    .with_priority(1)
}

/// Subscribes page `P` to input in `field`. The field validates and saves
/// after a pause in typing or immediately on Enter or loss of focus. Only
/// changes to the error below the field trigger a page redraw.
pub fn subscribe<P: 'static, T: Clone + PartialEq + 'static>(
    field: fn(&mut P) -> &mut TextSetting<T>,
    input: &Entity<InputState>,
    cx: &mut Context<P>,
) -> Subscription {
    cx.subscribe(input, move |page, _, event: &InputEvent, cx| match event {
        InputEvent::Change => field(page).changed(field, cx),
        InputEvent::PressEnter { .. } | InputEvent::Blur => {
            if field(page).commit(cx) {
                cx.notify();
            }
        }
        InputEvent::Focus => {}
    })
}
