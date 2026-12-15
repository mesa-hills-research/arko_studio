//! Settings › Sessions › Names lets you name a session with the first words
//! of its first message or have a model name it. For a model, choose which
//! methods to enable and the order to try them.
//!
//! Studio and the terminal share this setting in Arko's folder. The backend
//! reads and writes it off the UI thread. The app manages saves, so even if
//! Settings reopens during a save, the page shows the pending choice and
//! receives the result.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex};
use gpui_kit::*;

use super::SessionsPage;
use crate::backend::{
    Read, SessionNames, SharedBackend, Way, begin_read, observe_saves, save_state, write_names,
};
use crate::workers::curly;

/// The dropdown's two values.
const WORDS: &str = "words";
const MODEL: &str = "model";

/// The session naming settings and pending writes.
pub(super) struct Names {
    /// The latest response from the backend or `None` before the first
    /// response.
    read: Option<SessionNames>,
    /// The four naming methods in display order and whether each is enabled.
    list: Vec<(Way, bool)>,
    /// Whether a model names sessions.
    by_model: bool,
    /// Why the last save failed.
    error: Option<SharedString>,
    /// Whether a save is pending. The backend queue (`write_names`) runs
    /// even after the page closes.
    saving: bool,
    /// The current read. Starting a new read replaces it.
    reading: Option<Task<()>>,
}

impl Names {
    pub(super) fn new() -> Self {
        Self {
            read: None,
            list: arko::session_names::arranged(&arko::session_names::default_ways()),
            by_model: false,
            error: None,
            saving: false,
            reading: None,
        }
    }
}

impl SessionsPage {
    /// Subscribes to saves of the session naming settings.
    pub(super) fn observe_names(cx: &mut Context<Self>) -> Subscription {
        observe_saves::<Vec<Way>, _>(cx, |page, cx| page.follow_names_saves(cx))
    }

    /// Shows any pending choice and any error from the last save when the
    /// page opens.
    pub(super) fn open_names(&mut self, cx: &mut Context<Self>) {
        let state = save_state::<Vec<Way>>(cx);
        self.names.error = state.error.as_deref().map(|why| curly(why).into());
        if let Some(ways) = state.pending {
            self.names.saving = true;
            self.show_ways(&ways);
        }
        self.refresh_names(cx);
    }

    /// Tracks saves from all pages. Shows the pending choice until all saves
    /// finish, then displays the value on disk and any error from the last
    /// save.
    fn follow_names_saves(&mut self, cx: &mut Context<Self>) {
        let state = save_state::<Vec<Way>>(cx);
        if let Some(ways) = state.pending {
            self.names.saving = true;
            self.names.error = None;
            // This page's choice, or another page's.
            self.show_ways(&ways);
            cx.notify();
            return;
        }
        if !std::mem::take(&mut self.names.saving) {
            return;
        }
        self.names.error = state.error.as_deref().map(|why| curly(why).into());
        self.refresh_names(cx);
        cx.notify();
    }

    /// Shows `ways` as enabled in the given order. Preserves the list order
    /// if the same methods are already enabled in that order.
    fn show_ways(&mut self, ways: &[Way]) {
        if self.names_ways() == ways {
            return;
        }
        let names = &mut self.names;
        names.by_model = !ways.is_empty();
        if names.by_model {
            names.list = arko::session_names::arranged(ways);
        }
    }

    /// Loads the setting and any unmet requirements for each method in the
    /// background.
    pub(super) fn refresh_names(&mut self, cx: &mut Context<Self>) {
        let began = begin_read::<Vec<Way>>(cx);
        let backend = cx.global::<SharedBackend>().clone();
        let read = cx.background_spawn(async move { backend.session_names() });
        self.names.reading = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.adopt_names(read, began, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Applies the backend result for the read `began`. The page always
    /// shows unmet requirements for each method. It updates the methods only
    /// if no save is pending and no window requested or completed a save
    /// during the read. Otherwise a stale result could undo the latest
    /// change on screen.
    fn adopt_names(&mut self, read: SessionNames, began: Read<Vec<Way>>, cx: &App) {
        if began.is_current(cx) {
            self.show_ways(&read.ways);
        }
        self.names.read = Some(read);
    }

    /// Applies the result of the read `began` now (tests).
    #[cfg(test)]
    pub fn adopt_names_read(
        &mut self,
        read: SessionNames,
        began: Read<Vec<Way>>,
        cx: &mut Context<Self>,
    ) {
        self.adopt_names(read, began, cx);
        cx.notify();
    }

    /// Returns the enabled methods in the order stored in the setting.
    fn names_ways(&self) -> Vec<Way> {
        let names = &self.names;
        if !names.by_model {
            return Vec::new();
        }
        names
            .list
            .iter()
            .filter(|(_, on)| *on)
            .map(|(way, _)| *way)
            .collect()
    }

    /// Switches between the first words and model naming. Selecting a model
    /// enables the two methods that use a plan unless at least one method is
    /// already enabled.
    pub fn set_by_model(&mut self, by_model: bool, cx: &mut Context<Self>) {
        let names = &mut self.names;
        if names.by_model == by_model {
            return;
        }
        names.by_model = by_model;
        if by_model && names.list.iter().all(|(_, on)| !on) {
            names.list = arko::session_names::arranged(&arko::session_names::default_ways());
        }
        self.save_names(cx);
    }

    /// Enables or disables the method at index `at`.
    pub fn set_way(&mut self, at: usize, on: bool, cx: &mut Context<Self>) {
        if let Some(row) = self.names.list.get_mut(at) {
            row.1 = on;
            self.save_names(cx);
        }
    }

    /// Moves the method at index `at` up or down one position.
    pub fn move_way(&mut self, at: usize, up: bool, cx: &mut Context<Self>) {
        let to = if up { at.checked_sub(1) } else { Some(at + 1) };
        if let Some(to) = to.filter(|to| *to < self.names.list.len() && at < self.names.list.len())
        {
            self.names.list.swap(at, to);
            self.save_names(cx);
        }
    }

    /// Queues a save through the backend. It writes the latest requested
    /// list even after Settings closes and reports the result to every page
    /// showing the setting.
    fn save_names(&mut self, cx: &mut Context<Self>) {
        let names = &mut self.names;
        names.saving = true;
        names.error = None;
        write_names(self.names_ways(), cx);
        cx.notify();
    }

    pub(super) fn names_group(&self, this: &Entity<Self>) -> SettingGroup {
        let names = &self.names;
        let shown = (
            names.by_model,
            &names.list,
            names.read.as_ref().map(|read| &read.missing),
            names.error.as_deref(),
        );
        SettingGroup::new()
            .title("Names")
            .key(super::super::group_key("Names", &shown))
            .items(self.names_items(this))
    }

    /// Builds the Names rows. The first selects the first words or a model.
    /// For a model, the next rows list the methods and explain that the
    /// first words are the final fallback. Any save error appears at the
    /// end.
    pub fn names_items(&self, this: &Entity<Self>) -> Vec<SettingItem> {
        let names = &self.names;
        let mut items = vec![self.names_choice(this)];
        if names.by_model {
            let missing = |way| {
                names
                    .read
                    .as_ref()
                    .and_then(|read| read.lacks(way))
                    .map(curly)
            };
            for (at, (way, on)) in names.list.iter().enumerate() {
                items.push(way_item(
                    this,
                    at,
                    names.list.len(),
                    *way,
                    *on,
                    missing(*way),
                ));
            }
            items.push(SettingItem::render(|_, _, cx| {
                div()
                    .id("names-fallback")
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Then the first words.")
            }));
        }
        if let Some(error) = names.error.clone() {
            items.push(SettingItem::render(move |_, _, cx| {
                div()
                    .id("names-error")
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
            }));
        }
        items
    }

    /// Returns whether a model names sessions, the ordered methods with
    /// their enabled states, and any error from the last write (tests).
    #[cfg(test)]
    pub fn naming(&self) -> (bool, Vec<(Way, bool)>, Option<String>) {
        let names = &self.names;
        (
            names.by_model,
            names.list.clone(),
            names.error.as_ref().map(|error| error.to_string()),
        )
    }

    /// Builds the row for choosing the first words or a model.
    fn names_choice(&self, this: &Entity<Self>) -> SettingItem {
        let (shown, chosen) = (this.clone(), this.clone());
        SettingItem::new(
            "Session names",
            SettingField::dropdown(
                vec![
                    (WORDS.into(), "First words".into()),
                    (MODEL.into(), "Named by a model".into()),
                ],
                move |cx: &App| {
                    if shown.read(cx).names.by_model {
                        MODEL.into()
                    } else {
                        WORDS.into()
                    }
                },
                move |value: SharedString, cx: &mut App| {
                    chosen.update(cx, |page, cx| page.set_by_model(value == MODEL, cx));
                },
            )
            .default_value(WORDS),
        )
        .description(
            "With a model, a session’s first message goes to the provider that names it. Until it answers, and when no way works, the first words are the name.",
        )
        .keywords(["name", "title", "model", "haiku", "luna", "rename", "first message"])
    }
}

/// Builds the row at index `at` among `count` methods. It has a checkbox and
/// buttons to reorder the method. Any unmet requirements appear below it.
fn way_item(
    this: &Entity<SessionsPage>,
    at: usize,
    count: usize,
    way: Way,
    on: bool,
    lacks: Option<String>,
) -> SettingItem {
    let page = this.clone();
    let label = way.label();
    let item = SettingItem::new(
        label,
        SettingField::render(move |_, _, _| {
            let (toggle, up, down) = (page.clone(), page.clone(), page.clone());
            h_flex()
                .gap_1()
                .child(
                    Checkbox::new(("name-way", at))
                        .checked(on)
                        .accessibility_label(format!("Name sessions with {label}"))
                        .on_click(move |on, _, cx| {
                            let on = *on;
                            toggle.update(cx, |page, cx| page.set_way(at, on, cx));
                        }),
                )
                .child(
                    Button::new(("name-up", at))
                        .ghost()
                        .small()
                        .icon(IconName::ArrowUp)
                        .disabled(at == 0)
                        .accessibility_label(format!("Try {label} earlier"))
                        .on_click(move |_, _, cx| {
                            up.update(cx, |page, cx| page.move_way(at, true, cx));
                        }),
                )
                .child(
                    Button::new(("name-down", at))
                        .ghost()
                        .small()
                        .icon(IconName::ArrowDown)
                        .disabled(at + 1 == count)
                        .accessibility_label(format!("Try {label} later"))
                        .on_click(move |_, _, cx| {
                            down.update(cx, |page, cx| page.move_way(at, false, cx));
                        }),
                )
        }),
    )
    .keywords([
        "name",
        "title",
        "model",
        "claude",
        "chatgpt",
        "anthropic",
        "openai",
    ]);
    match lacks {
        Some(lacks) => item.description(lacks),
        None => item,
    }
}
