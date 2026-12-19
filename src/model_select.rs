//! A model field shows the selected model on a button. It opens a
//! searchable list grouped by access method. The field's first choice
//! ("Last used" or "Automatic") appears at the top. The final OpenRouter
//! row, "All OpenRouter models…", opens the full catalog in
//! [`crate::openrouter::browse`] with the current search text.

use std::rc::Rc;

use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::{ManagedTooltipExt as _, Tooltip};
use gpui_kit::component::{ActiveTheme as _, IconName, IndexPath, Sizable as _, Theme, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::backend::{Listed, ModelChoices, SharedBackend};

/// The field's model in `/model` syntax. An empty string denotes the
/// first choice.
pub type Chosen = Rc<dyn Fn(&App) -> SharedString>;
/// A callback that sets the model in `/model` syntax. `None` selects the
/// first choice.
pub type Choose = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

/// What the OpenRouter group's last row says.
pub const ALL_OPENROUTER: &str = "All OpenRouter models…";

pub struct ModelSelect {
    id: SharedString,
    /// The field's accessible name ("Model").
    what: SharedString,
    /// The first choice (for example, "Last used (Opus 5.5)").
    first: SharedString,
    models: Option<ModelChoices>,
    /// Details of recent OpenRouter selections, models Arko keeps in
    /// memory, and the model selected here.
    known: Vec<Listed>,
    _known: Option<Task<()>>,
    list: Entity<ListState<ModelList>>,
    open: bool,
    /// The button takes the width it's given.
    full_width: bool,
    chosen: Chosen,
    choose: Choose,
}

impl ModelSelect {
    /// Creates a field with test ID `id` and button ID `{id}-button`.
    pub fn new(
        id: impl Into<SharedString>,
        what: impl Into<SharedString>,
        chosen: Chosen,
        choose: Choose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let select = cx.entity().downgrade();
        let list = cx.new(|cx| {
            ListState::new(
                ModelList {
                    select,
                    sections: Vec::new(),
                    shown: Vec::new(),
                    chosen: SharedString::default(),
                    query: String::new(),
                    selected: None,
                },
                window,
                cx,
            )
            .searchable(true)
        });
        let mut this = Self {
            id: id.into(),
            what: what.into(),
            first: SharedString::default(),
            models: None,
            known: Vec::new(),
            _known: None,
            list,
            open: false,
            full_width: false,
            chosen,
            choose,
        };
        this.read_known(cx);
        this
    }

    /// Expands the button to fill the available width.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// Lists `models` after the first choice, `first`.
    pub fn set_models(
        &mut self,
        first: impl Into<SharedString>,
        models: Option<ModelChoices>,
        cx: &mut Context<Self>,
    ) {
        let first = first.into();
        if self.first != first || self.models != models {
            self.first = first;
            self.models = models;
            cx.notify();
        }
    }

    /// Reads the details of OpenRouter's models picked lately and of those
    /// arko keeps in memory, in the background, to name them.
    fn read_known(&mut self, cx: &mut Context<Self>) {
        let backend = cx.global::<SharedBackend>().clone();
        let reading = cx.background_spawn(async move {
            let mut known = backend.openrouter().recent();
            known.extend(backend.openrouter_models_kept().models);
            known
        });
        self._known = Some(cx.spawn(async move |this, cx| {
            let mut known = reading.await;
            this.update(cx, |this, cx| {
                // The one picked here, if arko doesn't know it yet.
                for model in &this.known {
                    if !known.iter().any(|found| found.name == model.name) {
                        known.push(model.clone());
                    }
                }
                if this.known != known {
                    this.known = known;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns what the chosen model's group needs that isn't there, in
    /// Arko's words ("OPENAI_API_KEY").
    pub fn needs(&self, cx: &App) -> Option<String> {
        let chosen = (self.chosen)(cx);
        let (group, _) = self.models.as_ref()?.listed(&chosen)?;
        group.needs.clone()
    }

    /// Returns why the chosen model's group can't be used, or `None` when it
    /// can.
    pub fn lack(&self, cx: &App) -> Option<arko::models::Lack> {
        self.models.as_ref()?.lack(&(self.chosen)(cx))
    }

    /// Returns the button label with the chosen model and how to access
    /// it.
    pub fn label(&self, cx: &App) -> SharedString {
        let chosen = (self.chosen)(cx);
        if chosen.is_empty() {
            return self.first.clone();
        }
        label_of(&chosen, self.models.as_ref(), &self.known).into()
    }

    /// Returns every label the button can show for the first choice and
    /// the models listed.
    fn labels(&self) -> Vec<SharedString> {
        let mut labels = vec![self.first.clone()];
        if let Some(models) = &self.models {
            for group in &models.groups {
                for model in &group.models {
                    labels.push(label_of(&model.name, Some(models), &self.known).into());
                }
            }
        }
        labels
    }

    /// Opens the list at the chosen model or closes it.
    pub fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open == self.open {
            return;
        }
        self.open = open;
        if open {
            self.read_known(cx);
            // The row of the chosen model, also when it names its OpenAI way
            // differently.
            let chosen = (self.chosen)(cx);
            let chosen = self
                .models
                .as_ref()
                .and_then(|models| models.listed(&chosen))
                .map_or(chosen, |(_, model)| SharedString::from(model.name.clone()));
            let sections = sections(&self.first, self.models.as_ref(), &self.known, &chosen);
            self.list.update(cx, |list, cx| {
                let typed = !list.delegate().query.is_empty();
                let delegate = list.delegate_mut();
                delegate.sections = sections;
                delegate.chosen = chosen.clone();
                delegate.show("");
                if typed {
                    list.set_query("", window, cx);
                }
                let at = list.delegate().position(&chosen);
                list.set_selected_index(at, window, cx);
                if let Some(at) = at {
                    list.scroll_to_item(at, ScrollStrategy::Center, window, cx);
                }
                list.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn pick(&mut self, row: Row, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.set_open(false, window, cx);
        match row {
            Row::Model { name, .. } => {
                let name = Some(name.to_string()).filter(|name| !name.is_empty());
                (self.choose)(name, window, cx);
            }
            Row::Browse { needs } => {
                let current = Some((self.chosen)(cx).to_string()).filter(|name| !name.is_empty());
                let (select, choose) = (cx.entity().downgrade(), self.choose.clone());
                crate::openrouter::browse(
                    crate::openrouter::Browse {
                        query,
                        current,
                        needs,
                        refuse_unusable: false,
                    },
                    Rc::new(move |model: Listed, window, cx| {
                        let name = model.name.clone();
                        select
                            .update(cx, |select, cx| {
                                select.known.retain(|known| known.name != name);
                                select.known.push(model);
                                cx.notify();
                            })
                            .ok();
                        choose(Some(name), window, cx)
                    }),
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }
}

impl Render for ModelSelect {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let select = cx.entity().downgrade();
        let label = self.label(cx);
        let mut labels = self.labels();
        let shown = labels
            .iter()
            .position(|listed| *listed == label)
            .unwrap_or_else(|| {
                labels.push(label.clone());
                labels.len() - 1
            });
        // A model that can't be used is dimmed, and says why.
        let needs = self.needs(cx);
        let spoken = match &needs {
            Some(needs) => format!("{}, {label}, needs {needs}", self.what),
            None => format!("{}, {label}", self.what),
        };
        Popover::new(self.id.clone())
            .anchor(Anchor::TopRight)
            .open(self.open)
            .on_open_change(move |open, window, cx| {
                select
                    .update(cx, |select, cx| select.set_open(*open, window, cx))
                    .ok();
            })
            .track_focus(&self.list.read(cx).focus_handle(cx))
            .when(self.full_width, |this| this.w_full())
            .trigger(
                // A set width, so choosing another model, even one picked
                // from the OpenRouter catalog, moves nothing.
                crate::settings_page::menu::button(
                    SharedString::from(format!("{}-button", self.id)),
                    &labels,
                    Some(shown),
                )
                .small()
                .map(|this| {
                    if self.full_width {
                        this.w_full()
                    } else {
                        this.w(rems(16.))
                    }
                })
                .accessibility_label(spoken)
                .when_some(needs, |this, needs| {
                    this.text_color(dimmed(cx.theme()))
                        .tooltip(format!("Needs {needs}"))
                }),
            )
            .child(
                div().w(rems(20.)).h(rems(22.)).child(
                    List::new(&self.list)
                        .small()
                        .search_placeholder("Find a model"),
                ),
            )
    }
}

/// A row of the list.
#[derive(Debug, Clone, PartialEq)]
enum Row {
    /// A model as `/model` takes it ("" for the first choice), and its
    /// name in the list.
    Model {
        name: SharedString,
        label: SharedString,
        /// The billing label for a model billed per token ("API, $5/$25").
        billing: Option<SharedString>,
        /// The screen reader label with the model name, access method, and
        /// what its group needs.
        spoken: SharedString,
        /// Additional search terms for the alias and access method.
        found_by: String,
        /// Why the row is dimmed, its tooltip ("Needs OPENAI_API_KEY"). The
        /// model's group needs something that isn't there.
        why: Option<SharedString>,
    },
    /// The full OpenRouter catalog and any unmet requirements for its
    /// models.
    Browse { needs: Option<String> },
}

/// A group of rows, with its heading (none for the first choice).
#[derive(Debug, Clone, PartialEq)]
struct Section {
    heading: Option<SharedString>,
    /// Whether the group can't be used yet, which dims it.
    dimmed: bool,
    rows: Vec<Row>,
}

/// Lists the field's first choice followed by each group in `models`.
/// An unlisted selection goes in the OpenRouter group if it fits there.
/// Other unlisted selections appear by raw name after the first choice.
fn sections(
    first: &SharedString,
    models: Option<&ModelChoices>,
    known: &[Listed],
    chosen: &str,
) -> Vec<Section> {
    let mut sections = vec![Section {
        heading: None,
        dimmed: false,
        rows: vec![Row::Model {
            name: SharedString::default(),
            label: first.clone(),
            billing: None,
            spoken: first.clone(),
            found_by: String::new(),
            why: None,
        }],
    }];
    let groups = models.map(|models| models.groups.as_slice()).unwrap_or(&[]);
    let listed = groups
        .iter()
        .flat_map(|group| &group.models)
        .any(|model| model.name == chosen);
    let mut placed = chosen.is_empty() || listed;
    for group in groups {
        let heading = &group.name;
        let needs = group.needs.as_deref();
        let billing = |name: &str| models.and_then(|models| models.billing(name));
        let row = |name: &str, label: String, found_by: String| {
            let billing = billing(name);
            Row::Model {
                name: name.to_string().into(),
                spoken: spoken_row(&label, group.way, billing.as_deref(), needs).into(),
                label: label.into(),
                billing: billing.map(SharedString::from),
                found_by: found_by.to_lowercase(),
                why: needs.map(|needs| format!("Needs {needs}").into()),
            }
        };
        let mut rows: Vec<Row> = group
            .models
            .iter()
            .map(|model| {
                row(
                    &model.name,
                    arko::models::display_name(&model.name),
                    format!("{} {} {heading}", model.name, model.alias),
                )
            })
            .collect();
        if crate::openrouter::is_group(group) {
            if !placed && crate::openrouter::slug(chosen).is_some() {
                rows.push(row(
                    chosen,
                    openrouter_name(chosen, known),
                    format!("{chosen} {heading}"),
                ));
                placed = true;
            }
            rows.push(Row::Browse {
                needs: group.needs.clone(),
            });
        }
        sections.push(Section {
            heading: Some(group.name.clone().into()),
            dimmed: needs.is_some(),
            rows,
        });
    }
    if !placed {
        sections[0].rows.push(Row::Model {
            name: chosen.to_string().into(),
            label: chosen.to_string().into(),
            billing: None,
            spoken: chosen.to_string().into(),
            found_by: chosen.to_lowercase(),
            why: None,
        });
    }
    sections
}

/// Formats a screen reader label from the model `label`, its group's short
/// `way`, `billing`, and what the group `needs` that isn't there ("Opus
/// 5.5, Anthropic API, $4/$20" or "GPT-6.2 Sol, OpenAI API, $2/$10, needs
/// OPENAI_API_KEY").
pub(crate) fn spoken_row(
    label: &str,
    way: Option<&str>,
    billing: Option<&str>,
    needs: Option<&str>,
) -> String {
    let mut spoken = label.to_string();
    if let Some(way) = way {
        spoken.push_str(", ");
        spoken.push_str(way);
    }
    if let Some(billing) = billing.and_then(|billing| spoken_billing(way.unwrap_or(""), billing)) {
        spoken.push_str(", ");
        spoken.push_str(billing);
    }
    if let Some(needs) = needs {
        spoken.push_str(", needs ");
        spoken.push_str(needs);
    }
    spoken
}

/// Formats `billing` for a screen reader after the access method `way`.
/// Omits a repeated "API" from Arko's label ("Anthropic API, $4/$20"
/// instead of "Anthropic API, API, $4/$20"). Returns `None` if nothing
/// remains.
fn spoken_billing<'a>(way: &str, billing: &'a str) -> Option<&'a str> {
    if !way.ends_with("API") {
        return Some(billing);
    }
    let rest = billing
        .strip_prefix("API")
        .map_or(billing, |rest| rest.trim_start_matches(',').trim_start());
    (!rest.is_empty()).then_some(rest)
}

/// Formats `name` for the button with its group's way ("Opus 5.5 ·
/// Anthropic API"). An unlisted model is recognized as OpenRouter's by its
/// slug and otherwise shown as written.
pub fn label_of(name: &str, models: Option<&ModelChoices>, known: &[Listed]) -> String {
    let listed = models
        .and_then(|models| models.listed(name))
        .map(|(group, model)| (group, arko::models::display_name(&model.name)));
    match listed {
        Some((group, label)) => match group.way {
            Some(way) => format!("{label} · {way}"),
            None => label,
        },
        // With the OpenRouter models picked lately, or before the list is read.
        None if crate::openrouter::slug(name).is_some() => {
            let group = models.and_then(|models| {
                models
                    .groups
                    .iter()
                    .find(|group| crate::openrouter::is_group(group))
            });
            format!(
                "{} · {}",
                openrouter_name(name, known),
                group
                    .and_then(|group| group.way)
                    .unwrap_or("OpenRouter API")
            )
        }
        None => name.to_string(),
    }
}

/// Returns the OpenRouter display name from `known` or the name Arko
/// derives from the slug.
fn openrouter_name(name: &str, known: &[Listed]) -> String {
    known
        .iter()
        .find(|model| model.name == name)
        .map(|model| model.label.clone())
        .unwrap_or_else(|| arko::models::display_name(name))
}

/// The colour of a group that can't be used yet, the kit's colour for
/// disabled controls' text.
pub(crate) fn dimmed(theme: &Theme) -> Hsla {
    theme.muted_foreground.opacity(0.5)
}

/// Model rows matching the search.
pub struct ModelList {
    select: WeakEntity<ModelSelect>,
    sections: Vec<Section>,
    /// The sections that match the search, by index into `sections`, each
    /// with its rows that do.
    shown: Vec<(usize, Vec<usize>)>,
    chosen: SharedString,
    query: String,
    selected: Option<IndexPath>,
}

impl ModelList {
    /// Shows the rows that match `query`. "All OpenRouter models…" always
    /// shows with its group, to look further.
    fn show(&mut self, query: &str) {
        self.query = query.to_string();
        let query = query.trim().to_lowercase();
        self.shown = self
            .sections
            .iter()
            .enumerate()
            .filter_map(|(at, section)| {
                let rows: Vec<usize> = section
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| match row {
                        Row::Model {
                            label, found_by, ..
                        } => {
                            query.is_empty()
                                || label.to_lowercase().contains(&query)
                                || found_by.contains(&query)
                        }
                        Row::Browse { .. } => true,
                    })
                    .map(|(ix, _)| ix)
                    .collect();
                (!rows.is_empty()).then_some((at, rows))
            })
            .collect();
    }

    fn row(&self, ix: IndexPath) -> Option<&Row> {
        let (section, rows) = self.shown.get(ix.section)?;
        self.sections.get(*section)?.rows.get(*rows.get(ix.row)?)
    }

    fn position(&self, name: &str) -> Option<IndexPath> {
        self.shown
            .iter()
            .enumerate()
            .flat_map(|(section, (_, rows))| {
                (0..rows.len()).map(move |row| IndexPath::default().section(section).row(row))
            })
            .find(|ix| matches!(self.row(*ix), Some(Row::Model { name: n, .. }) if n == name))
    }
}

impl ListDelegate for ModelList {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.show(query);
        Task::ready(())
    }

    fn sections_count(&self, _: &App) -> usize {
        self.shown.len().max(1)
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.shown.get(section).map_or(0, |(_, rows)| rows.len())
    }

    fn render_section_header(
        &mut self,
        section: usize,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<impl IntoElement> {
        let (at, _) = self.shown.get(section)?;
        let section = self.sections.get(*at)?;
        let heading = section.heading.clone()?;
        Some(
            div()
                .px_2()
                .pt_2()
                .pb_0p5()
                .text_xs()
                .text_color(if section.dimmed {
                    dimmed(cx.theme())
                } else {
                    cx.theme().muted_foreground
                })
                .child(heading),
        )
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let id = SharedString::from(format!("model-row-{}-{}", ix.section, ix.row));
        let item = match self.row(ix)? {
            Row::Model {
                name,
                label,
                billing,
                spoken,
                why,
                ..
            } => ListItem::new(id.clone())
                .child(
                    h_flex()
                        .id(SharedString::from(format!("{id}-content")))
                        .w_full()
                        .gap_2()
                        .justify_between()
                        .when(why.is_some(), |this| this.text_color(dimmed(cx.theme())))
                        .child(label.clone())
                        .when_some(billing.clone(), |this, billing| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(if why.is_some() {
                                        dimmed(cx.theme())
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .child(billing),
                            )
                        })
                        .when_some(why.clone(), |this, why| {
                            this.managed_tooltip(move |window, cx| {
                                Tooltip::new(why.clone()).build(window, cx)
                            })
                        }),
                )
                .accessibility_label(spoken.clone())
                .confirmed(*name == self.chosen)
                .check_icon(IconName::Check),
            Row::Browse { needs } => ListItem::new(id)
                .accessibility_label(match needs {
                    Some(needs) => format!("All OpenRouter models, needs {needs}"),
                    None => "All OpenRouter models".to_string(),
                })
                .child(
                    h_flex()
                        .text_color(match needs {
                            Some(_) => dimmed(cx.theme()),
                            None => cx.theme().muted_foreground,
                        })
                        .child(ALL_OPENROUTER),
                ),
        };
        Some(item)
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
        let Some(row) = self.selected.and_then(|ix| self.row(ix)).cloned() else {
            return;
        };
        let (select, query) = (self.select.clone(), self.query.trim().to_string());
        window.defer(cx, move |window, cx| {
            select
                .update(cx, |select, cx| select.pick(row, query, window, cx))
                .ok();
        });
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let select = self.select.clone();
        window.defer(cx, move |window, cx| {
            select
                .update(cx, |select, cx| select.set_open(false, window, cx))
                .ok();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Row, label_of, sections, spoken_billing, spoken_row};
    use crate::backend::{ModelChoice, ModelChoices, ModelGroup};
    use arko::OpenAiAuth::{ApiKey, ChatGpt};

    pub(crate) fn models() -> ModelChoices {
        let group = |name: &str, way, needs: Option<&str>, models: &[(&str, &str)]| ModelGroup {
            name: name.into(),
            needs: needs.map(str::to_string),
            models: models
                .iter()
                .map(|(name, alias)| ModelChoice {
                    name: (*name).into(),
                    alias: (*alias).into(),
                    billing: None,
                })
                .collect(),
            openai_auth: None,
            way: Some(way),
        };
        ModelChoices {
            groups: vec![
                group(
                    "Anthropic · API",
                    "Anthropic API",
                    None,
                    &[("claude-opus-5-5", "opus")],
                ),
                group(
                    "OpenRouter · API",
                    "OpenRouter API",
                    Some("OPENROUTER_API_KEY"),
                    &[("openrouter:moonshotai/kimi-k3", "")],
                ),
            ],
            ..ModelChoices::default()
        }
    }

    /// The menu of a session with `default` for plain OpenAI names that
    /// reaches the providers in `reachable`.
    fn menu(default: Option<arko::OpenAiAuth>, reachable: &[&str]) -> ModelChoices {
        let status = arko::remote::Models {
            openai_auth: default.map(|way| way.describe().into()),
            reachable: reachable.iter().map(|key| key.to_string()).collect(),
            ..Default::default()
        };
        let groups = arko::models::menu(&status, |name| arko::models::needs(&status, name));
        ModelChoices::from_arko(groups, &status)
    }

    /// Returns the short name of the OpenAI group of `way`.
    fn way_of(models: &ModelChoices, way: arko::OpenAiAuth) -> &'static str {
        let group = models
            .groups
            .iter()
            .find(|group| group.openai_auth == Some(way));
        group.unwrap().way.unwrap()
    }

    #[test]
    fn the_button_names_the_model_and_its_group() {
        let models = models();
        let known = crate::backend::sample_catalog(std::time::SystemTime::now()).models;
        assert_eq!(
            label_of("claude-opus-5-5", Some(&models), &known),
            "Opus 5.5 · Anthropic API"
        );
        assert_eq!(
            label_of("openrouter:moonshotai/kimi-k3", Some(&models), &known),
            "Kimi K3 · OpenRouter API"
        );
        // An OpenRouter model the list leaves out goes with its group,
        // also before the list is read.
        assert_eq!(
            label_of("openrouter:z-ai/glm-5", Some(&models), &known),
            "GLM 5 · OpenRouter API"
        );
        assert_eq!(
            label_of("openrouter:z-ai/glm-5", None, &known),
            "GLM 5 · OpenRouter API"
        );
        // Without its details, arko names it from its slug.
        assert_eq!(
            label_of("openrouter:z-ai/glm-5", Some(&models), &[]),
            "Glm 5 · OpenRouter API"
        );
        assert_eq!(label_of("gpt-9", Some(&models), &known), "gpt-9");
        // A group of models Arko doesn't know has no way to name.
        let mut unknown = models.clone();
        unknown.groups[0].way = None;
        assert_eq!(
            label_of("claude-opus-5-5", Some(&unknown), &known),
            "Opus 5.5"
        );
    }

    /// Each OpenAI model is named by the group Arko lists it in, whichever
    /// way is the default and whichever form the name takes.
    #[test]
    fn each_openai_way_names_its_own_group() {
        for default in [ChatGpt, ApiKey] {
            let models = menu(Some(default), &["chatgpt", "openai"]);
            for (name, way) in [
                ("gpt-6.2-sol", default),
                ("sol", default),
                ("chatgpt:gpt-6.2-sol", ChatGpt),
                ("chatgpt:sol", ChatGpt),
                ("openai:gpt-6.2-sol", ApiKey),
                ("openai:sol", ApiKey),
            ] {
                assert_eq!(
                    label_of(name, Some(&models), &[]),
                    format!("GPT-6.2 Sol · {}", way_of(&models, way)),
                    "{default:?} {name}"
                );
            }
            assert_eq!(way_of(&models, ChatGpt), "ChatGPT Plan");
            assert_eq!(way_of(&models, ApiKey), "OpenAI API");
        }
    }

    /// Without an OpenAI credential, Arko lists plain names in the ChatGPT
    /// plan's group. Their rows and buttons name that group, without an API
    /// price.
    #[test]
    fn without_a_credential_plain_names_are_the_plan_groups() {
        let models = menu(None, &["anthropic"]);
        let plan = models
            .groups
            .iter()
            .find(|group| group.models.iter().any(|model| model.name == "gpt-6.2-sol"))
            .unwrap();
        assert_eq!(plan.openai_auth, Some(ChatGpt));
        assert!(plan.needs.is_some());
        assert_eq!(models.billing("gpt-6.2-sol"), None);
        assert_eq!(
            label_of("gpt-6.2-sol", Some(&models), &[]),
            "GPT-6.2 Sol · ChatGPT Plan"
        );
        let rows = sections(&"Automatic".into(), Some(&models), &[], "");
        let at = 1 + models
            .groups
            .iter()
            .position(|group| group == plan)
            .unwrap();
        let Row::Model {
            billing,
            spoken,
            why,
            ..
        } = &rows[at].rows[0]
        else {
            panic!("{:?}", rows[at].rows[0]);
        };
        assert!(rows[at].dimmed);
        assert_eq!(billing, &None);
        assert_eq!(
            spoken.as_ref(),
            format!(
                "GPT-6.2 Sol, ChatGPT Plan, needs {}",
                plan.needs.as_deref().unwrap()
            )
        );
        assert_eq!(
            why.as_deref(),
            Some(format!("Needs {}", plan.needs.as_deref().unwrap()).as_str())
        );
    }

    /// A screen reader hears the billing without the "API" the way already
    /// says, and nothing more when that was all of it.
    #[test]
    fn the_spoken_billing_says_api_once() {
        assert_eq!(
            spoken_billing("Anthropic API", "API, $4/$20"),
            Some("$4/$20")
        );
        assert_eq!(spoken_billing("Anthropic API", "API"), None);
        assert_eq!(spoken_billing("OpenRouter", "API"), Some("API"));
        assert_eq!(
            spoken_billing("ChatGPT Plan", "API, $2/$8"),
            Some("API, $2/$8")
        );
    }

    /// Announce the model name, its group, billing, and what the group
    /// needs the same way in the composer and Settings.
    #[test]
    fn a_row_is_heard_with_its_group_billing_and_needs() {
        assert_eq!(
            spoken_row("Opus 5.5", Some("Anthropic API"), Some("API, $4/$20"), None),
            "Opus 5.5, Anthropic API, $4/$20"
        );
        assert_eq!(
            spoken_row("Opus 5.5", Some("Claude Plan"), None, None),
            "Opus 5.5, Claude Plan"
        );
        assert_eq!(
            spoken_row(
                "GPT-6.2 Sol",
                Some("OpenAI API"),
                Some("API, $2/$10"),
                Some("OPENAI_API_KEY")
            ),
            "GPT-6.2 Sol, OpenAI API, $2/$10, needs OPENAI_API_KEY"
        );
        assert_eq!(
            spoken_row(
                "Kimi K3",
                Some("OpenRouter API"),
                Some("API"),
                Some("OPENROUTER_API_KEY")
            ),
            "Kimi K3, OpenRouter API, needs OPENROUTER_API_KEY"
        );
        assert_eq!(
            spoken_row("Example", None, Some("API, $1/$2"), None),
            "Example, API, $1/$2"
        );
    }

    /// A group that can't be used is dimmed under its own heading, and its
    /// rows say what it needs.
    #[test]
    fn a_group_that_cant_be_used_is_dimmed_with_its_reason() {
        let rows = sections(&"Last used".into(), Some(&models()), &[], "");
        assert_eq!(rows[1].heading.as_deref(), Some("Anthropic · API"));
        assert!(!rows[1].dimmed);
        assert_eq!(rows[2].heading.as_deref(), Some("OpenRouter · API"));
        assert!(rows[2].dimmed);
        assert!(matches!(
            &rows[2].rows[0],
            Row::Model { why: Some(why), .. } if why == "Needs OPENROUTER_API_KEY"
        ));
        assert!(matches!(&rows[1].rows[0], Row::Model { why: None, .. }));
    }

    /// Insert an unlisted OpenRouter selection just before the catalog
    /// button in the OpenRouter group. Other unlisted models appear by
    /// raw name at the end of the first section.
    #[test]
    fn an_unlisted_choice_still_shows() {
        let models = models();
        let rows = sections(
            &"Last used".into(),
            Some(&models),
            &[],
            "openrouter:z-ai/glm-5",
        );
        let openrouter = &rows[2].rows;
        assert_eq!(openrouter.len(), 3);
        assert!(
            matches!(&openrouter[1], Row::Model { name, .. } if name == "openrouter:z-ai/glm-5")
        );
        assert!(matches!(openrouter[2], Row::Browse { .. }));
        let rows = sections(&"Last used".into(), Some(&models), &[], "gpt-9");
        assert_eq!(rows[0].rows.len(), 2);
    }
}
