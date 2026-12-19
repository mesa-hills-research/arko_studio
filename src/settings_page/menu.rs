//! Menus of values in Settings. A menu's button is as wide as its longest
//! label whichever value is chosen, so choosing one moves nothing on the
//! page. A value whose label leaves something out says it in the menu, under
//! the label.

use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::SettingField;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// A value in a menu, its label, and what the menu says under the label.
#[derive(Clone)]
pub struct Choice<T> {
    pub value: T,
    pub label: SharedString,
    pub note: Option<SharedString>,
}

impl<T> Choice<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            note: None,
        }
    }

    /// Adds `note` under the label in the menu.
    pub fn note(mut self, note: Option<impl Into<SharedString>>) -> Self {
        self.note = note.map(Into::into);
        self
    }
}

/// Builds a menu showing the label of `current`. Choosing a value calls
/// `choose`. Tests find the button by its ID `btn`, as they find the kit's
/// menus.
pub fn menu<T: Clone + PartialEq + 'static>(
    choices: Vec<Choice<T>>,
    current: impl Fn(&App) -> T + 'static,
    choose: impl Fn(T, &mut App) + 'static,
) -> SettingField<SharedString> {
    tipped_menu(choices, None, current, choose)
}

/// Builds a [`menu`] as wide as the longest of its labels and of `room`,
/// the labels it can offer at other times (when another setting changes
/// what it lists).
pub fn roomy_menu<T: Clone + PartialEq + 'static>(
    choices: Vec<Choice<T>>,
    room: Vec<SharedString>,
    current: impl Fn(&App) -> T + 'static,
    choose: impl Fn(T, &mut App) + 'static,
) -> SettingField<SharedString> {
    build(choices, None, room, None, current, choose)
}

/// Builds a [`menu`] that says what the setting does in its tooltip and
/// accessible name, rather than under its title.
pub fn tipped_menu<T: Clone + PartialEq + 'static>(
    choices: Vec<Choice<T>>,
    tip: Option<&'static str>,
    current: impl Fn(&App) -> T + 'static,
    choose: impl Fn(T, &mut App) + 'static,
) -> SettingField<SharedString> {
    build(choices, tip, Vec::new(), None, current, choose)
}

/// Builds a [`tipped_menu`] that shows why its last choice wasn't saved,
/// `error`, in a bubble under it with the test ID `error_id`, over the rows
/// below.
pub fn erring_menu<T: Clone + PartialEq + 'static>(
    choices: Vec<Choice<T>>,
    tip: Option<&'static str>,
    error: Option<(&'static str, SharedString)>,
    current: impl Fn(&App) -> T + 'static,
    choose: impl Fn(T, &mut App) + 'static,
) -> SettingField<SharedString> {
    build(choices, tip, Vec::new(), error, current, choose)
}

fn build<T: Clone + PartialEq + 'static>(
    choices: Vec<Choice<T>>,
    tip: Option<&'static str>,
    room: Vec<SharedString>,
    error: Option<(&'static str, SharedString)>,
    current: impl Fn(&App) -> T + 'static,
    choose: impl Fn(T, &mut App) + 'static,
) -> SettingField<SharedString> {
    let choices = Rc::new(choices);
    let choose = Rc::new(choose);
    SettingField::render(move |options, _, cx| {
        let now = current(cx);
        let shown = choices.iter().position(|choice| choice.value == now);
        let mut labels: Vec<SharedString> =
            choices.iter().map(|choice| choice.label.clone()).collect();
        let label = shown.map(|ix| labels[ix].clone()).unwrap_or_default();
        labels.extend(room.iter().cloned());
        let muted = cx.theme().muted_foreground;
        let (items, choose) = (choices.clone(), choose.clone());
        let beside = options.layout() == Axis::Horizontal;
        let bubble = error.clone().map(|(id, error)| {
            super::fields::error_bubble(id, error, beside, cx).into_any_element()
        });
        let button = button("btn", &labels, shown)
            .with_size(options.size())
            .when(options.layout() == Axis::Vertical, |this| this.w_full())
            .disabled(options.is_disabled())
            .when_some(tip, |this, tip| {
                this.tooltip(tip)
                    .accessibility_label(format!("{label}. {tip}"))
            })
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                items.iter().enumerate().fold(menu, |menu, (ix, choice)| {
                    let item = match choice.note.clone() {
                        None => PopupMenuItem::new(choice.label.clone()),
                        Some(note) => {
                            let label = choice.label.clone();
                            // Named text gives the item its accessible name,
                            // the label and then the note.
                            PopupMenuItem::element(move |_, _| {
                                v_flex()
                                    .child(Text::new(("label", ix).into(), label.clone()))
                                    .child(
                                        div()
                                            .id(("menu-note", ix))
                                            .test_support()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(Text::new(("note", ix).into(), note.clone())),
                                    )
                            })
                        }
                    };
                    let (value, choose) = (choice.value.clone(), choose.clone());
                    menu.item(
                        item.checked(Some(ix) == shown)
                            .on_click(move |_, _, cx| choose(value.clone(), cx)),
                    )
                })
            });
        div()
            .relative()
            .max_w_full()
            .when(options.layout() == Axis::Vertical, |this| this.w_full())
            .child(button)
            .children(bubble)
    })
}

/// Builds the button of a menu showing `labels[shown]`. It's as wide as the
/// longest label, whichever is shown, and screen readers hear the label
/// shown unless the caller names the button otherwise.
pub fn button(id: impl Into<ElementId>, labels: &[SharedString], shown: Option<usize>) -> Button {
    let label = shown
        .and_then(|ix| labels.get(ix).cloned())
        .unwrap_or_default();
    // Every label in one place with only the one shown visible.
    let stack = div()
        .grid()
        .min_w_0()
        .children(labels.iter().enumerate().map(|(ix, label)| {
            div()
                .row_start(1)
                .col_start(1)
                .min_w_0()
                .whitespace_nowrap()
                .text_ellipsis()
                .when(Some(ix) != shown, |this| this.invisible())
                .child(label.clone())
        }));
    Button::new(id)
        .outline()
        // A label longer than the row truncates. The menu shows it in full.
        .max_w_full()
        .dropdown_caret(true)
        .accessibility_label(label)
        .child(stack)
}
