//! Settings › Models & accounts › OpenRouter lists available models and
//! controls how OpenRouter routes each request. You can set zero data
//! retention, data collection, region, and precision, choose providers, and
//! specify their order.
//!
//! Studio and the terminal share `openrouter.json` in Arko's folder. The
//! backend reads and writes settings on a background thread. The app
//! finishes queued saves even after Settings closes.

use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, enclosing_radius, h_flex,
};
use gpui_kit::component::{switch::Switch, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use arko::openrouter::{Control, Precision, Region, Sort, slugs};

use super::fields::TYPING_REST;
use super::menu;
use crate::backend::{
    Catalog, OpenRouterSaved, OpenRouterSettings, SharedBackend, begin_openrouter_read,
    change_openrouter, observe_openrouter_changes, openrouter_change_error, openrouter_changing,
    sentence,
};
use crate::workers::curly;

/// The introduction above the OpenRouter rows.
const ABOUT: &str = "Your account’s privacy settings at openrouter.ai apply too. Open sessions use a change from their next request.";

/// The most recent OpenRouter settings and model list.
pub struct OpenRouterPart {
    settings: Option<OpenRouterSettings>,
    catalog: Option<Catalog>,
    /// The models are being fetched.
    fetching: bool,
    only: Entity<InputState>,
    ignore: Entity<InputState>,
    /// Whether a local change rules out models and requires a new fetch
    /// after saving.
    refilter: bool,
    /// The provider list to save after a pause in typing.
    typing: Option<(Providers, Task<()>)>,
    _read: Option<Task<()>>,
    _fetch: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// Which provider list a field holds.
#[derive(Clone, Copy, PartialEq)]
enum Providers {
    Only,
    Ignore,
}

impl OpenRouterPart {
    /// Loads Arko's settings and cached model list. Fetches a fresh list if
    /// the cache is stale.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let only = field("Any", window, cx);
        let ignore = field("None", window, cx);
        let subscriptions = vec![
            cx.subscribe(&only, |this, _, event: &InputEvent, cx| {
                this.typed(Providers::Only, event, cx)
            }),
            cx.subscribe(&ignore, |this, _, event: &InputEvent, cx| {
                this.typed(Providers::Ignore, event, cx)
            }),
            // Show pending changes from any window until the queue drains,
            // then show the saved settings.
            observe_openrouter_changes(cx, |this, cx| {
                if !openrouter_changing(cx) {
                    this.settle(cx);
                }
                cx.notify();
            }),
        ];
        // Closing Settings saves what's typed.
        cx.on_release(|this, cx| {
            if let Some((which, _)) = this.typing.take() {
                this.save_providers(which, cx);
            }
        })
        .detach();
        let mut this = Self {
            settings: None,
            catalog: None,
            fetching: false,
            only,
            ignore,
            refilter: false,
            typing: None,
            _read: None,
            _fetch: None,
            _subscriptions: subscriptions,
        };
        this.read(cx);
        this.fetch(false, cx);
        this
    }

    /// Reloads settings in the background in case the terminal changed them.
    /// Discards the settings if any window requested or completed a save
    /// during the read.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let backend = cx.global::<SharedBackend>().clone();
        let began = begin_openrouter_read(cx);
        let reading =
            cx.background_spawn(
                async move { (backend.openrouter(), backend.openrouter_models_kept()) },
            );
        self._read = Some(cx.spawn(async move |this, cx| {
            let (settings, catalog) = reading.await;
            this.update(cx, |this, cx| {
                if began.is_current(cx) {
                    this.settings = Some(settings);
                }
                if this.catalog.is_none() || catalog.fetched.is_some() {
                    this.catalog = Some(catalog);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Shows the saved settings after the last pending change. Reloads the
    /// file if the save failed. If a change here ruled out any models, the
    /// page fetches the list again with the saved settings.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if openrouter_change_error(cx).is_some() {
            self.read(cx);
        } else if let Some(saved) = cx
            .try_global::<OpenRouterSaved>()
            .and_then(OpenRouterSaved::settings)
        {
            self.settings = Some(saved.clone());
        }
        if std::mem::take(&mut self.refilter) {
            self.fetch(false, cx);
        }
    }

    /// Refreshes stale OpenRouter models in the background. Set `force` to
    /// fetch them immediately regardless of age.
    pub fn fetch(&mut self, force: bool, cx: &mut Context<Self>) {
        self.fetching = true;
        cx.notify();
        let backend = cx.global::<SharedBackend>().clone();
        let fetching = cx.background_spawn(async move { backend.openrouter_models(force) });
        self._fetch = Some(cx.spawn(async move |this, cx| {
            let catalog = fetching.await;
            this.update(cx, |this, cx| {
                this.catalog = Some(catalog);
                this.fetching = false;
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn settings(&self) -> Option<&OpenRouterSettings> {
        self.settings.as_ref()
    }

    /// Returns the last save error until a save succeeds.
    pub fn problem(&self, cx: &App) -> Option<String> {
        openrouter_change_error(cx).map(|why| curly(&why))
    }

    /// Shows `change` immediately and queues it behind earlier changes. The
    /// app applies it to the settings at save time to preserve edits from
    /// other windows or the terminal. All windows show the saved settings
    /// once the queue drains.
    pub(super) fn change(
        &mut self,
        change: impl Fn(&mut OpenRouterSettings) + Send + Sync + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.make(change, cx) {
            cx.notify();
        }
    }

    /// Displays `change` and requests a save. Returns whether the settings
    /// changed.
    fn make(
        &mut self,
        change: impl Fn(&mut OpenRouterSettings) + Send + Sync + 'static,
        cx: &mut App,
    ) -> bool {
        let Some(before) = self.settings.clone() else {
            return false;
        };
        let mut settings = before.clone();
        change(&mut settings);
        if settings == before {
            return false;
        }
        self.refilter |= settings.zdr() != before.zdr() || settings.region() != before.region();
        self.settings = Some(settings);
        change_openrouter(Arc::new(change), cx);
        true
    }

    /// Saves edits to a provider list after a pause in typing. Enter, loss
    /// of focus, or closing Settings triggers an immediate save.
    fn typed(&mut self, which: Providers, event: &InputEvent, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                let resting = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TYPING_REST).await;
                    this.update(cx, |this, cx| {
                        this.typing = None;
                        if this.save_providers(which, cx) {
                            cx.notify();
                        }
                    })
                    .ok();
                });
                self.typing = Some((which, resting));
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                self.typing = None;
                if self.save_providers(which, cx) {
                    cx.notify();
                }
            }
            InputEvent::Focus => {}
        }
    }

    /// Saves the provider list entered in `which`. Returns whether the
    /// settings changed.
    fn save_providers(&mut self, which: Providers, cx: &mut App) -> bool {
        let typed = self.input(which).read(cx).value();
        let providers = slugs(&typed);
        self.make(
            move |settings| match which {
                Providers::Only => settings.set_only(providers.clone()),
                Providers::Ignore => settings.set_ignore(providers.clone()),
            },
            cx,
        )
    }

    fn input(&self, which: Providers) -> &Entity<InputState> {
        match which {
            Providers::Only => &self.only,
            Providers::Ignore => &self.ignore,
        }
    }

    /// Returns the Only these providers and Never these providers fields
    /// (tests).
    #[cfg(test)]
    pub fn inputs(&self) -> (Entity<InputState>, Entity<InputState>) {
        (self.only.clone(), self.ignore.clone())
    }

    /// Formats the model count and fetch time for the Models row.
    pub fn models_words(&self) -> String {
        let Some(catalog) = &self.catalog else {
            return "Loading…".into();
        };
        let mut words = match (catalog.models.len(), catalog.updated()) {
            (0, _) if self.fetching => "Loading…".to_string(),
            (0, _) if catalog.fetched.is_some() => {
                "None with tool use under these settings".to_string()
            }
            (0, _) => "Not loaded yet".to_string(),
            (count, Some(updated)) => format!("{count} with tool use, {updated}"),
            (count, None) => format!("{count} with tool use"),
        };
        if let Some(problem) = &catalog.problem {
            words = format!(
                "{}. {}",
                sentence(&words).trim_end_matches('.'),
                sentence(problem)
            );
            words = curly(&words);
        }
        words
    }

    /// Builds the OpenRouter group with `focus` on the first row. Set
    /// `marked` to highlight that row when Settings opens from the
    /// composer's OpenRouter settings.
    pub fn group(
        &self,
        this: &Entity<Self>,
        focus: Option<FocusHandle>,
        marked: bool,
        cx: &App,
    ) -> SettingGroup {
        let Some(settings) = &self.settings else {
            return SettingGroup::new()
                .title("OpenRouter")
                .description(ABOUT)
                .item(
                    SettingItem::new("Routing", SettingField::render(|_, _, _| div()))
                        .description("Checking…"),
                );
        };
        let implied = settings.data_collection_implied();
        let description = match self.problem(cx) {
            Some(problem) => format!("{} {ABOUT}", sentence(&problem)),
            None => ABOUT.to_string(),
        };
        let theme = cx.theme();
        // The highlight follows the switch track 1 px outside its edge. Both
        // are pill-shaped unless the theme radius is below 4 px. Then the
        // track uses that radius and the ring adds 1 px.
        let ring = theme.ring;
        let ring_radius = if theme.radius >= px(4.) {
            theme.radius_full()
        } else {
            enclosing_radius(theme.radius, px(1.))
        };
        SettingGroup::new()
            .title("OpenRouter")
            .description(description)
            .items([
                SettingItem::new(Control::Zdr.label(), {
                    let (page, toggling) = (this.clone(), this.clone());
                    SettingField::render(move |_, _, cx| {
                        let on = page
                            .read(cx)
                            .settings
                            .as_ref()
                            .is_some_and(OpenRouterSettings::zdr);
                        let toggle = toggling.clone();
                        let switch = Switch::new("openrouter-zdr")
                            .checked(on)
                            .accessibility_label(Control::Zdr.label())
                            .on_click(move |on, _, cx| {
                                let on = *on;
                                toggle.update(cx, |part, cx| {
                                    part.change(move |settings| settings.set_zdr(on), cx)
                                });
                            });
                        let keyed = toggling.clone();
                        // Highlight the row and give it keyboard focus when
                        // the composer opens Settings here.
                        h_flex()
                            .id("account-openrouter-settings")
                            .test_support()
                            .when_some(focus.clone(), |this, focus| {
                                this.track_focus(&focus).on_key_down(
                                    move |event: &KeyDownEvent, window, cx| {
                                        let keystroke = &event.keystroke;
                                        if focus.is_focused(window)
                                            && !keystroke.modifiers.modified()
                                            && matches!(keystroke.key.as_str(), "enter" | "space")
                                        {
                                            cx.stop_propagation();
                                            keyed.update(cx, |part, cx| {
                                                part.change(
                                                    |settings| settings.set_zdr(!settings.zdr()),
                                                    cx,
                                                )
                                            });
                                        }
                                    },
                                )
                            })
                            .rounded(ring_radius)
                            .when(marked, |this| this.border_1().border_color(ring))
                            .child(switch)
                    })
                    .on_reset(
                        {
                            let page = this.clone();
                            move |cx| {
                                page.read(cx)
                                    .settings
                                    .as_ref()
                                    .is_some_and(OpenRouterSettings::zdr)
                            }
                        },
                        {
                            let page = this.clone();
                            move |_, cx| {
                                page.update(cx, |part, cx| {
                                    part.change(|settings| settings.set_zdr(false), cx)
                                })
                            }
                        },
                    )
                })
                .description(curly(Control::Zdr.about()))
                .keywords(["openrouter", "zdr", "privacy", "retention"]),
                SettingItem::new(
                    Control::DataCollection.label(),
                    self.switch(
                        this,
                        "openrouter-data-collection",
                        Control::DataCollection.label(),
                        |settings| {
                            settings.deny_data_collection() || settings.data_collection_implied()
                        },
                        OpenRouterSettings::deny_data_collection,
                        |settings, on| settings.set_deny_data_collection(on),
                        // Said on the switch, so the row keeps its height.
                        implied.then_some("Zero data retention covers it."),
                    ),
                )
                .disabled(implied)
                .description(curly(Control::DataCollection.about()))
                .keywords(["openrouter", "privacy", "training", "data collection"]),
                SettingItem::new(
                    Control::Region.label(),
                    self.dropdown(
                        this,
                        "openrouter-region",
                        Control::Region.label(),
                        Region::ALL
                            .iter()
                            .map(|region| (region.word(), region.label())),
                        |settings| settings.region().word(),
                        |settings, word| {
                            if let Some(region) = Region::ALL.into_iter().find(|r| r.word() == word)
                            {
                                settings.set_region(region)
                            }
                        },
                        Region::Any.word(),
                    ),
                )
                .description(curly(Control::Region.about()))
                .keywords(["openrouter", "region", "residency", "us", "eu"]),
                SettingItem::new(
                    Control::Sort.label(),
                    self.dropdown(
                        this,
                        "openrouter-sort",
                        Control::Sort.label(),
                        Sort::ALL.iter().map(|sort| (sort.word(), sort.label())),
                        |settings| settings.sort().word(),
                        |settings, word| {
                            if let Some(sort) = Sort::ALL.into_iter().find(|s| s.word() == word) {
                                settings.set_sort(sort)
                            }
                        },
                        Sort::Default.word(),
                    ),
                )
                .description(curly(Control::Sort.about()))
                .keywords(["openrouter", "sort", "price", "throughput", "latency"]),
                SettingItem::new(
                    Control::Precision.label(),
                    self.dropdown(
                        this,
                        "openrouter-precision",
                        Control::Precision.label(),
                        Precision::ALL
                            .iter()
                            .chain(
                                (settings.precision() == Precision::Custom)
                                    .then_some(&Precision::Custom),
                            )
                            .map(|precision| (precision.word(), precision.label())),
                        |settings| settings.precision().word(),
                        |settings, word| {
                            if let Some(precision) =
                                Precision::ALL.into_iter().find(|p| p.word() == word)
                            {
                                settings.set_precision(precision)
                            }
                        },
                        Precision::Any.word(),
                    ),
                )
                .description(curly(Control::Precision.about()))
                .keywords([
                    "openrouter",
                    "quantization",
                    "precision",
                    "fp8",
                    "bf16",
                ]),
                self.providers_item(this, Providers::Only)
                    .description(curly(Control::Only.about()))
                    .keywords(["openrouter", "providers", "only"]),
                self.providers_item(this, Providers::Ignore)
                    .description(curly(Control::Ignore.about()))
                    .keywords(["openrouter", "providers", "ignore", "never"]),
                SettingItem::new("Models", {
                    let page = this.clone();
                    let fetching = self.fetching;
                    SettingField::render(move |_, _, _| {
                        let page = page.clone();
                        Button::new("openrouter-refresh")
                            .outline()
                            .small()
                            .label("Refresh")
                            .loading(fetching)
                            .on_click(move |_, _, cx| {
                                page.update(cx, |part, cx| part.fetch(true, cx))
                            })
                    })
                })
                .description(self.models_words())
                .keywords(["openrouter", "models", "catalog", "refresh"]),
            ])
    }

    /// Builds a switch named `title` for screen readers. `get` returns the
    /// displayed value and `set_now` returns the saved value for Reset. A
    /// `disabled` switch shows why in its tooltip.
    #[allow(clippy::too_many_arguments)]
    fn switch(
        &self,
        this: &Entity<Self>,
        id: &'static str,
        title: &'static str,
        get: fn(&OpenRouterSettings) -> bool,
        set_now: fn(&OpenRouterSettings) -> bool,
        set: fn(&mut OpenRouterSettings, bool),
        disabled: Option<&'static str>,
    ) -> SettingField<SharedString> {
        let (page, dirty, reset) = (this.clone(), this.clone(), this.clone());
        SettingField::render(move |_, _, cx| {
            let on = page.read(cx).settings.as_ref().is_some_and(get);
            let page = page.clone();
            Switch::new(id)
                .checked(on)
                .disabled(disabled.is_some())
                .when_some(disabled, |this, why| this.tooltip(why))
                // Screen readers hear why it's dimmed too.
                .accessibility_label(match disabled {
                    Some(why) => format!("{title}. {why}"),
                    None => title.to_string(),
                })
                .on_click(move |on, _, cx| {
                    let on = *on;
                    page.update(cx, |part, cx| {
                        part.change(move |settings| set(settings, on), cx)
                    });
                })
        })
        .on_reset(
            move |cx| dirty.read(cx).settings.as_ref().is_some_and(set_now),
            move |_, cx| {
                reset.update(cx, |part, cx| {
                    part.change(move |settings| set(settings, false), cx)
                })
            },
        )
    }

    /// Builds a menu from `options` (word, label) with `default` as the
    /// default choice. Screen readers announce `title` and the current
    /// choice for the button.
    #[allow(clippy::too_many_arguments)]
    fn dropdown<'a>(
        &self,
        this: &Entity<Self>,
        id: &'static str,
        title: &'static str,
        options: impl Iterator<Item = (&'a str, &'a str)>,
        get: fn(&OpenRouterSettings) -> &'static str,
        set: fn(&mut OpenRouterSettings, &str),
        default: &'static str,
    ) -> SettingField<SharedString> {
        let (page, dirty, reset) = (this.clone(), this.clone(), this.clone());
        let options: Vec<(SharedString, SharedString)> = options
            .map(|(word, label)| (word.to_string().into(), label.to_string().into()))
            .collect();
        SettingField::render(move |_, _, cx| {
            let current = page.read(cx).settings.as_ref().map(get).unwrap_or(default);
            // As wide as the longest label, so a choice moves nothing.
            let mut labels: Vec<SharedString> =
                options.iter().map(|(_, label)| label.clone()).collect();
            let shown = options
                .iter()
                .position(|(word, _)| word == current)
                .unwrap_or_else(|| {
                    labels.push(current.into());
                    labels.len() - 1
                });
            let label = labels[shown].clone();
            let (options, page) = (options.clone(), page.clone());
            menu::button(id, &labels, Some(shown))
                .small()
                .accessibility_label(format!("{title}, {label}"))
                .dropdown_menu(move |menu, _, _| {
                    options.iter().fold(menu, |menu, (word, label)| {
                        let (word, page) = (word.clone(), page.clone());
                        menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(word == current)
                                .on_click(move |_, _, cx| {
                                    let word = word.clone();
                                    page.update(cx, |part, cx| {
                                        part.change(move |settings| set(settings, &word), cx)
                                    })
                                }),
                        )
                    })
                })
        })
        .on_reset(
            move |cx| {
                dirty
                    .read(cx)
                    .settings
                    .as_ref()
                    .is_some_and(|settings| get(settings) != default)
            },
            move |_, cx| {
                reset.update(cx, |part, cx| {
                    part.change(move |settings| set(settings, default), cx)
                })
            },
        )
    }

    /// Builds a field for a comma-separated list of provider slugs.
    fn providers_item(&self, this: &Entity<Self>, which: Providers) -> SettingItem {
        let (title, id) = match which {
            Providers::Only => (Control::Only.label(), "openrouter-only"),
            Providers::Ignore => (Control::Ignore.label(), "openrouter-ignore"),
        };
        let list = move |settings: &OpenRouterSettings| match which {
            Providers::Only => settings.only().to_vec(),
            Providers::Ignore => settings.ignore().to_vec(),
        };
        let input = self.input(which).clone();
        let page = this.clone();
        let (dirty, reset) = (this.clone(), this.clone());
        SettingItem::new(
            title,
            SettingField::render(move |_, window, cx| {
                // Shows the list as saved, unless it's being typed.
                let saved = page
                    .read(cx)
                    .settings
                    .as_ref()
                    .map(list)
                    .unwrap_or_default();
                let typed = input.read(cx).value();
                if slugs(&typed) != saved && !input.read(cx).focus_handle(cx).is_focused(window) {
                    input.update(cx, |input, cx| {
                        input.set_value(saved.join(", "), window, cx)
                    });
                }
                v_flex()
                    .id(id)
                    .test_support()
                    .child(Input::new(&input).small().w(rems(14.)).aria_label(title))
            })
            .on_reset(
                move |cx| {
                    dirty
                        .read(cx)
                        .settings
                        .as_ref()
                        .is_some_and(|settings| !list(settings).is_empty())
                },
                move |_, cx| {
                    reset.update(cx, |part, cx| {
                        part.change(
                            move |settings| match which {
                                Providers::Only => settings.set_only(Vec::new()),
                                Providers::Ignore => settings.set_ignore(Vec::new()),
                            },
                            cx,
                        )
                    })
                },
            ),
        )
    }
}
