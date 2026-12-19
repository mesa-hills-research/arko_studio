//! Studio identifies OpenRouter models by name. The composer's model list
//! and the model settings both open the full OpenRouter catalog in this
//! browser.

use std::rc::Rc;

use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::tooltip::{ManagedTooltipExt as _, Tooltip};
use gpui_kit::component::{ActiveTheme as _, IconName, IndexPath, Sizable as _, WindowExt as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::backend::{Catalog, Listed, ModelGroup, SharedBackend};

/// The prefix for OpenRouter names in `/model` syntax
/// (`openrouter:vendor/slug`).
pub const PREFIX: &str = "openrouter:";

/// Returns the OpenRouter slug from `name` (for example,
/// `openrouter:moonshotai/kimi-k3`). Arko accepts any nonempty slug
/// without whitespace.
pub fn slug(name: &str) -> Option<&str> {
    name.strip_prefix(PREFIX)
        .filter(|slug| !slug.is_empty() && !slug.contains(char::is_whitespace))
}

/// Returns whether `group` is OpenRouter's in a model list. It holds the
/// OpenRouter models picked lately, or Arko's suggestion before any.
pub fn is_group(group: &ModelGroup) -> bool {
    group.models.iter().any(|model| slug(&model.name).is_some())
}

/// A callback that sets the selected OpenRouter model.
pub type OnChoose = Rc<dyn Fn(Listed, &mut Window, &mut App)>;

/// How the browser opens.
#[derive(Debug, Clone, Default)]
pub struct Browse {
    /// The initial search query.
    pub query: String,
    /// The current model marked with a check in the list.
    pub current: Option<String>,
    /// What OpenRouter models need that isn't there ("OPENROUTER_API_KEY").
    /// The list is dimmed and its rows say it.
    pub needs: Option<String>,
    /// Whether missing requirements block selection. A session about to
    /// start requires a usable model. Settings can still select one.
    pub refuse_unusable: bool,
}

/// Opens the catalog at `browse.query` after the invoking action finishes
/// so a closing menu can restore focus. Refreshes Arko's cached catalog
/// first if stale. Selecting a model closes the dialog and calls
/// `choose`.
pub fn browse(browse: Browse, choose: OnChoose, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| open(browse, choose, window, cx));
}

fn open(browse: Browse, choose: OnChoose, window: &mut Window, cx: &mut App) {
    let browser = cx.new(|cx| Browser::new(browse, choose, window, cx));
    let content = browser.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let browser = content.clone();
        dialog
            .w(px(620.))
            .title("OpenRouter models")
            .content(move |content, _, _| content.child(browser.clone()))
    });
    browser.update(cx, |browser, cx| browser.focus(window, cx));
}

/// The search field, models, and available model details in the browser.
pub struct Browser {
    list: Entity<ListState<CatalogList>>,
    /// The catalog, `None` while it is fetched.
    catalog: Option<Catalog>,
    _fetch: Task<()>,
}

impl Browser {
    fn new(browse: Browse, choose: OnChoose, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = browse.query.clone();
        let list = cx.new(|cx| {
            ListState::new(
                CatalogList {
                    models: Vec::new(),
                    shown: Vec::new(),
                    current: browse.current.clone(),
                    query: String::new(),
                    locked: browse.refuse_unusable && browse.needs.is_some(),
                    needs: browse.needs.map(SharedString::from),
                    selected: None,
                    choose,
                },
                window,
                cx,
            )
            .searchable(true)
        });
        if !query.is_empty() {
            list.update(cx, |list, cx| list.set_query(&query, window, cx));
        }
        let backend = cx.global::<SharedBackend>().clone();
        let fetching = cx.background_spawn(async move { backend.openrouter_models(false) });
        let fetch = cx.spawn_in(window, async move |this, cx| {
            let catalog = fetching.await;
            this.update_in(cx, |this, window, cx| this.show(catalog, window, cx))
                .ok();
        });
        Self {
            list,
            catalog: None,
            _fetch: fetch,
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.list.update(cx, |list, cx| list.focus(window, cx));
    }

    /// Lists `catalog` entries matching the current query.
    fn show(&mut self, catalog: Catalog, window: &mut Window, cx: &mut Context<Self>) {
        let models = catalog.models.clone();
        self.catalog = Some(catalog);
        self.list.update(cx, |list, cx| {
            list.delegate_mut().models = models;
            let query = list.delegate().query.clone();
            list.set_query(&query, window, cx);
            // The first search ran on an empty list. Select the current model
            // in the results if possible, otherwise the first match.
            match list.delegate().current_position() {
                Some(at) => {
                    list.set_selected_index(Some(at), window, cx);
                    list.scroll_to_item(at, ScrollStrategy::Center, window, cx);
                }
                None if !list.delegate().shown.is_empty() => {
                    list.set_selected_index(Some(IndexPath::default()), window, cx)
                }
                None => {}
            }
        });
        cx.notify();
    }

    /// Returns the catalog's models or `None` while fetching them
    /// (tests).
    pub fn models(&self) -> Option<&[Listed]> {
        self.catalog
            .as_ref()
            .map(|catalog| catalog.models.as_slice())
    }
}

impl Render for Browser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let status = match &self.catalog {
            None => Some(("Loading…".to_string(), muted)),
            Some(catalog) => match &catalog.problem {
                Some(problem) => Some((crate::backend::sentence(problem), danger)),
                None if catalog.models.is_empty() => Some((
                    "OpenRouter offers no models with tool use under these routing settings."
                        .to_string(),
                    muted,
                )),
                None => None,
            },
        };
        v_flex()
            .id("openrouter-browser")
            .test_support()
            .gap_2()
            .child(
                div().h(rems(26.)).child(
                    List::new(&self.list)
                        .small()
                        .search_placeholder("Find a model"),
                ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child(
                        div()
                            .id("openrouter-browser-status")
                            .test_support()
                            .when_some(status, |this, (text, color)| {
                                this.text_color(color).child(text)
                            }),
                    )
                    .child("Context, and the price per million tokens in and out"),
            )
    }
}

/// Returns indices into `models` for matches to `query`. Prefix matches
/// come first as in [`Catalog::search`].
pub fn search(models: &[Listed], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<usize> = (0..models.len())
        .filter(|at| models[*at].matches(&query))
        .collect();
    if !query.is_empty() {
        found.sort_by_key(|at| {
            let model = &models[*at];
            !(model.slug().to_lowercase().starts_with(&query)
                || model.label.to_lowercase().starts_with(&query))
        });
    }
    found
}

/// The catalog's models that match the search.
pub struct CatalogList {
    models: Vec<Listed>,
    /// Indexes into `models`.
    shown: Vec<usize>,
    current: Option<String>,
    /// The search query as typed.
    query: String,
    /// Its models can't be chosen.
    locked: bool,
    /// What its models need that isn't there, which dims them.
    needs: Option<SharedString>,
    selected: Option<IndexPath>,
    choose: OnChoose,
}

impl CatalogList {
    fn model(&self, ix: IndexPath) -> Option<&Listed> {
        self.models.get(*self.shown.get(ix.row)?)
    }

    fn current_position(&self) -> Option<IndexPath> {
        let current = self.current.as_deref()?;
        self.shown
            .iter()
            .position(|at| self.models[*at].name == current)
            .map(IndexPath::new)
    }
}

impl ListDelegate for CatalogList {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.to_string();
        self.shown = search(&self.models, query);
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.shown.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let model = self.model(ix)?;
        let muted = match self.needs {
            Some(_) => crate::model_select::dimmed(cx.theme()),
            None => cx.theme().muted_foreground,
        };
        let checked = self.current.as_deref() == Some(model.name.as_str());
        let slug = model.slug().to_string();
        let spoken = format!("{}, {}", model.label, model.details());
        Some(
            ListItem::new(ix.row)
                .disabled(self.locked)
                .confirmed(checked)
                .check_icon(IconName::Check)
                .accessibility_label(match &self.needs {
                    Some(needs) => format!("{spoken}, needs {needs}"),
                    None => spoken,
                })
                .child(
                    h_flex()
                        .id(("openrouter-model", ix.row))
                        .w_full()
                        .gap_3()
                        .justify_between()
                        .when(self.needs.is_some(), |this| this.text_color(muted))
                        .when_some(self.needs.clone(), |this, needs| {
                            this.managed_tooltip(move |window, cx| {
                                Tooltip::new(format!("Needs {needs}")).build(window, cx)
                            })
                        })
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .child(div().flex_none().child(model.label.clone()))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(slug),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(muted)
                                .child(model.short()),
                        ),
                ),
        )
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if self.locked {
            return;
        }
        let Some(model) = self.selected.and_then(|ix| self.model(ix)).cloned() else {
            return;
        };
        let choose = self.choose.clone();
        window.defer(cx, move |window, cx| {
            window.close_dialog(cx);
            choose(model, window, cx);
        });
    }

    /// Passes Esc to the browser dialog to close it. Closing it here as
    /// well would dismiss the underlying dialog (for example, a profile
    /// editor).
    fn cancel(&mut self, _: &mut Window, _: &mut Context<ListState<Self>>) {}
}

#[cfg(test)]
mod tests {
    use super::{search, slug};

    #[test]
    fn a_slug_is_what_follows_the_prefix() {
        assert_eq!(slug("openrouter:z-ai/glm-5"), Some("z-ai/glm-5"));
        assert_eq!(slug("openrouter:"), None);
        assert_eq!(slug("claude-opus-5-5"), None);
        assert_eq!(slug("openrouter:a b"), None);
    }

    /// The search finds a model by its name or its slug, those that start
    /// with what's typed first.
    #[test]
    fn the_search_puts_models_that_start_with_it_first() {
        let catalog = crate::backend::sample_catalog(std::time::SystemTime::now());
        let names = |query: &str| -> Vec<String> {
            search(&catalog.models, query)
                .into_iter()
                .map(|at| catalog.models[at].label.clone())
                .collect()
        };
        assert_eq!(names("kimi"), ["Kimi K3"]);
        assert_eq!(names("moonshot"), ["Kimi K3"]);
        // DeepSeek starts with "de", and Claude only has it inside.
        assert_eq!(names("de")[0], "DeepSeek V4");
        assert_eq!(names("").len(), 6);
    }
}
