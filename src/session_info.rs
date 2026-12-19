//! Open Session info from the title, Session › Info, or the command
//! palette. The popover shows the session folder, mode, models, handover
//! sizes, and context window. It lists settings, MCP servers, skills,
//! indexes, the main agent's notes, the session ID, and the data folder.
//!
//! Studio changes live settings through the same commands as the terminal
//! app. The popover identifies settings that can't change once a
//! conversation starts.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arko::code_mode::Tools;
use arko::details::{HandoverFacts, IndexFacts, IndexWatch, McpFacts, SessionFacts, SkillsFacts};
use arko::kept_notes::{KeptNotes, Note};
use arko::remote::{Reading, WindowSetting};
use arko::{ModelChoice, ProjectFiles, WorkerBilling};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, WindowExt as _,
    button::{Button, ButtonVariants as _, Toggle, ToggleGroup},
    h_flex,
    tooltip::ManagedTooltipExt as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::backend::Mode;
use crate::live::LiveSession;
use crate::session_view::{HomeFolder, shown_folder};
use crate::status_bar::run;
use crate::workers::{
    applies_to_next_worker, billing_note, budget_about, copies_about, curly, depth_about,
    models_note,
};
use arko::workers;

/// The reason some settings can no longer change.
pub const FIXED: &str = "Fixed once the conversation started.";

/// Arko's reason for disabling tool changes during a turn.
const TOOLS_AFTER_TURN: &str = "Change tools after the turn ends.";

/// The time a switch or segment displays the user's choice before
/// deferring to session status. Status updates arrive about half a second
/// after a change and explain any refusal.
pub const HOLD: std::time::Duration = std::time::Duration::from_secs(3);

/// Returns the displayed value from `settings` for a control ID. Switches
/// use "on" or "off" and segmented groups use the choice name.
fn current(control: &str, settings: &arko::remote::LiveSettings) -> Option<String> {
    let switch = |on: bool| Some(if on { "on" } else { "off" }.to_string());
    match control {
        "outside-access" => switch(settings.outside),
        "text-replies" => switch(settings.text_replies),
        "cc-compact" => switch(settings.cc_compact),
        "project-workers" => switch(settings.worker_project_instructions),
        "project-instructions" => Some(settings.project_instructions.name().to_string()),
        "worker-models" => Some(settings.worker_models.name().to_string()),
        "worker-billing" => Some(settings.worker_billing.name().to_string()),
        "api-budget" => switch(settings.api_budget.is_some()),
        "worker-depth" => Some(settings.worker_depth.to_string()),
        "message-copies" => switch(settings.message_copies),
        "worker-retry-cap" => switch(settings.worker_retry_cap.is_some()),
        _ => None,
    }
}

/// Returns the control label for the tools available to agents.
pub fn tools_label(tools: Tools) -> &'static str {
    match tools {
        Tools::Classic => "Classic",
        Tools::Both => "Both",
        Tools::Code => "Code",
    }
}

/// Says how agents use `tools`, where its label leaves something out.
pub fn tools_note(tools: Tools) -> Option<&'static str> {
    match tools {
        Tools::Classic => None,
        Tools::Both => Some("Adds run_code, which calls tools from JavaScript, many in one step."),
        Tools::Code => Some("Files, shell and search only through run_code."),
    }
}

/// Arko's word on a change of tools once the conversation has started,
/// the same whichever tools are chosen.
const TOOLS_CHANGE: &str = "A change rereads the conversation without the prompt cache.";

/// What a change of tools does in a conversation that keeps its tools,
/// such as one on an agy: model.
const TOOLS_NEW_ONLY: &str = "New conversations take a change.";

/// Intermediate context window sizes in Arko's `/settings` between the
/// model's default and maximum.
const WINDOW_STEPS: [usize; 6] = [300_000, 400_000, 500_000, 600_000, 700_000, 800_000];

/// Lists the context sizes for the model in `window` using the same steps
/// as Arko's `/settings`. Includes the default, intermediate round sizes,
/// and the maximum.
fn window_sizes(window: &WindowSetting) -> Vec<usize> {
    std::iter::once(window.default)
        .chain(
            WINDOW_STEPS
                .into_iter()
                .filter(|size| *size > window.default && *size < window.max),
        )
        .chain((window.max > window.default).then_some(window.max))
        .collect()
}

/// Builds the command to set the model's context window to `size`. Use
/// `default` and `max` at the two limits.
fn window_command(window: &WindowSetting, size: usize) -> String {
    let size = if size == window.default {
        "default".to_string()
    } else if size == window.max {
        "max".to_string()
    } else {
        handover_value(size)
    };
    format!("/context-window {} {size}", window.model)
}

/// What the context window does. The Model row names the model.
fn window_about(window: &WindowSetting) -> String {
    format!(
        "On the ChatGPT login, in every session. {} by default, up to {}. The handover size follows it unless you set one.",
        handover_value(window.default),
        handover_value(window.max)
    )
}

/// Returns `label` followed by `note`, if there is one, for a tooltip.
fn labelled_note(label: &str, note: Option<String>) -> String {
    match note {
        Some(note) => format!("{label}. {note}"),
        None => label.to_string(),
    }
}

/// Capitalizes the command argument for the segment that selects who
/// chooses worker models. The tooltip uses Arko's full label.
fn short_choice(choice: ModelChoice) -> String {
    let name = choice.name();
    let mut letters = name.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// A choice the user made that the session's status doesn't show yet.
struct Held {
    control: &'static str,
    value: String,
    /// The value reported when the user made the choice. A different
    /// value means the session responded or another action changed the
    /// setting (for example, a typed command). The reported value then
    /// replaces the pending choice.
    before: Option<String>,
    _expires: Task<()>,
}

/// Session details loaded off the UI thread.
#[derive(Debug, Clone)]
pub struct Facts {
    pub session: SessionFacts,
    pub mcp: McpFacts,
    pub skills: Result<SkillsFacts, String>,
    /// The workspace's search indexes.
    pub indexes: Vec<IndexFacts>,
    /// The main agent's notes in the session folder or the reason the
    /// file couldn't be read.
    pub notes: Result<Vec<Note>, String>,
}

/// Labels a saved note's audience in Session info ("For the main agent").
fn note_audience(note: &Note) -> String {
    format!("For {}", note.audience.describe())
}

/// Formats the exact handover size for Session info and `/handover-at`.
/// Uses "950k" for whole thousands and the full count ("950,500")
/// otherwise. Never rounds.
pub fn handover_value(tokens: usize) -> String {
    if tokens.is_multiple_of(1000) {
        return format!("{}k", tokens / 1000);
    }
    let digits = tokens.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Formats a handover size set for the session's worker model when it
/// differs from the worker default `group`. Uses the terminal's
/// `/session` format ("300k for new workers on sonnet").
fn workers_model_size(handover: &HandoverFacts, group: usize) -> Option<String> {
    let model = handover.workers_model_size.as_ref()?;
    (handover.workers_at != group).then(|| {
        format!(
            "{} for new workers on {model}",
            handover_value(handover.workers_at)
        )
    })
}

use arko::commands::{parse_background_after, parse_handover_size};
use arko::monitors::{self, Wakes, parse_wakes};

/// Converts the time during which monitor warnings can wake the agent to
/// a number for field comparisons. Uses seconds up to one day, 0 for
/// never, `u64::MAX` for always, and one less for auto.
fn wakes_number(wakes: Wakes) -> u64 {
    match wakes {
        Wakes::Never => 0,
        Wakes::For(seconds) => seconds,
        Wakes::Auto => u64::MAX - 1,
        Wakes::Always => u64::MAX,
    }
}

/// Formats the delay before a running command moves to the background in
/// `/background-after` syntax ("off", "90s", "10m", or "1h").
pub fn background_value(seconds: u64) -> String {
    match seconds {
        0 => "off".into(),
        seconds if seconds % 3_600 == 0 => format!("{}h", seconds / 3_600),
        seconds if seconds % 60 == 0 => format!("{}m", seconds / 60),
        seconds => format!("{seconds}s"),
    }
}

/// Builds the command to set `field` from `text`. Returns `None` for
/// empty input or the current value (`current`). Returns `Err` with the
/// reason for invalid input.
pub fn field_command(field: Field, text: &str, current: u64) -> Result<Option<String>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let value = match field {
        Field::HandoverMain | Field::HandoverWorkers => parse_handover_size(text)? as u64,
        Field::BackgroundAfter => parse_background_after(text)?,
        Field::MonitorWakes => wakes_number(parse_wakes(text)?),
    };
    if value == current {
        return Ok(None);
    }
    Ok(Some(match field {
        Field::HandoverMain => format!("/handover-at main {}", handover_value(value as usize)),
        Field::HandoverWorkers => {
            format!("/handover-at workers {}", handover_value(value as usize))
        }
        Field::BackgroundAfter => format!("/background-after {}", background_value(value)),
        Field::MonitorWakes => parse_wakes(text)?.command(),
    }))
}

/// Editable text fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    HandoverMain,
    HandoverWorkers,
    BackgroundAfter,
    MonitorWakes,
}

impl Field {
    /// Returns the ID tests find the field's error by.
    fn error_id(self) -> &'static str {
        match self {
            Field::HandoverMain => "handover-main-error",
            Field::HandoverWorkers => "handover-workers-error",
            Field::BackgroundAfter => "background-after-error",
            Field::MonitorWakes => "monitor-wakes-error",
        }
    }

    /// Returns the setting for this field in `reading` in tokens or
    /// seconds.
    fn current(self, reading: &Reading) -> u64 {
        let settings = &reading.settings;
        match self {
            Field::HandoverMain => settings.handover_at as u64,
            Field::HandoverWorkers => settings.workers_handover_at as u64,
            Field::BackgroundAfter => settings.background_after,
            Field::MonitorWakes => wakes_number(settings.monitor_wakes),
        }
    }

    /// The field's value in `reading`.
    fn value(self, reading: &Reading) -> String {
        let settings = &reading.settings;
        match self {
            Field::HandoverMain => Some(settings.handover_at)
                .filter(|at| *at > 0)
                .map(handover_value)
                .unwrap_or_default(),
            Field::HandoverWorkers => Some(settings.workers_handover_at)
                .filter(|at| *at > 0)
                .map(handover_value)
                .unwrap_or_default(),
            Field::BackgroundAfter => background_value(settings.background_after),
            Field::MonitorWakes => settings.monitor_wakes.shown(),
        }
    }
}

/// Session details for previews and screenshots without a live session.
#[derive(Debug, Clone)]
pub struct Preview {
    pub title: String,
    pub mode: Mode,
    pub workspace: Option<PathBuf>,
    pub id: String,
    pub dir: Option<PathBuf>,
    pub reading: Arc<Reading>,
}

/// The session's facts the info shows.
struct About {
    title: String,
    mode: Mode,
    workspace: Option<PathBuf>,
    id: String,
    dir: Option<PathBuf>,
    reading: Arc<Reading>,
}

/// The Session info popover for the current window's session.
pub struct SessionInfo {
    session: Option<Entity<LiveSession>>,
    preview: Option<Preview>,
    facts: Option<Facts>,
    /// The session and opening attempt these details belong to.
    facts_for: Option<(EntityId, u64)>,
    /// Whether Session info is visible and follows session openings.
    open: bool,
    /// Choices displayed until session status catches up.
    held: Vec<Held>,
    /// The session opening these pending choices and errors belong to.
    controls_for: Option<(EntityId, u64)>,
    /// Validation errors by field.
    errors: std::collections::HashMap<Field, SharedString>,
    fields: Vec<(Field, Entity<InputState>)>,
    _load: Option<Task<()>>,
    /// Reads the session's own facts again while the info shows
    /// ([`Self::follow_session_facts`]).
    _follow: Option<Task<()>>,
    _session: Option<Subscription>,
    _fields: Vec<Subscription>,
}

impl SessionInfo {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields: Vec<(Field, Entity<InputState>)> = [
            (Field::HandoverMain, "950k"),
            (Field::HandoverWorkers, "200k"),
            (Field::BackgroundAfter, "10m or off"),
            (Field::MonitorWakes, "auto, 2h or always"),
        ]
        .into_iter()
        .map(|(field, placeholder)| {
            (
                field,
                cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)),
            )
        })
        .collect();
        let subscriptions = fields
            .iter()
            .map(|(field, input)| {
                let field = *field;
                cx.subscribe_in(input, window, move |this, input, event, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => {
                            let value = input.read(cx).value().to_string();
                            this.apply(field, &value, window, cx);
                        }
                        // What's typed is checked as it's typed.
                        InputEvent::Change => {
                            let value = input.read(cx).value().to_string();
                            let current = field.current(&this.reading(cx));
                            this.set_error(field, field_command(field, &value, current).err(), cx);
                        }
                        // Leaving a field unapplied shows the setting again.
                        InputEvent::Blur => {
                            this.set_error(field, None, cx);
                            this.sync_fields(window, cx)
                        }
                        _ => {}
                    }
                })
            })
            .collect();
        Self {
            session: None,
            preview: None,
            facts: None,
            facts_for: None,
            open: false,
            held: Vec::new(),
            controls_for: None,
            errors: std::collections::HashMap::new(),
            fields,
            _load: None,
            _follow: None,
            _session: None,
            _fields: subscriptions,
        }
    }

    /// Shows `session`'s info.
    pub fn set_session(
        &mut self,
        session: Option<Entity<LiveSession>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.as_ref().map(Entity::entity_id) == session.as_ref().map(Entity::entity_id) {
            return;
        }
        self.facts = None;
        self.facts_for = None;
        self._load = None;
        self._session = session.as_ref().map(|session| {
            cx.observe_in(session, window, |this, _, window, cx| {
                this.follow_controls(cx);
                this.sync_fields(window, cx);
                this.follow_facts(cx);
                cx.notify();
            })
        });
        self.session = session;
        self.follow_controls(cx);
        self.sync_fields(window, cx);
        self.follow_facts(cx);
        cx.notify();
    }

    fn follow_controls(&mut self, cx: &App) {
        let opening = self
            .session
            .as_ref()
            .map(|session| (session.entity_id(), session.read(cx).opening()));
        if self.controls_for != opening {
            self.controls_for = opening;
            self.held.clear();
            self.errors.clear();
        }
    }

    /// Sets whether the popover is visible. Loads details when it opens
    /// and again if the session reopens while it's visible.
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.load(cx);
            self.follow_session_facts(cx);
        } else {
            self._follow = None;
        }
    }

    /// Refreshes session details every
    /// [`DETAILS_EVERY`](crate::live::DETAILS_EVERY) while Session info
    /// is visible. Commands can change a model's handover size without a
    /// status update. Servers, skills, indexes, and notes retain their
    /// values from when the popover opened.
    fn follow_session_facts(&mut self, cx: &mut Context<Self>) {
        self._follow = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(crate::live::DETAILS_EVERY)
                    .await;
                // Apply the result only to the session opening it came from.
                let Ok(details) = this.update(cx, |this, cx| {
                    let session = this.session.as_ref()?;
                    let live = session.read(cx);
                    let opening = (session.entity_id(), live.opening());
                    Some((opening, live.link()?.details.clone()))
                }) else {
                    break;
                };
                let Some((opening, details)) = details else {
                    continue;
                };
                let read = cx.background_spawn(async move { details.session() }).await;
                let updated = this.update(cx, |this, cx| {
                    if this.facts_for == Some(opening)
                        && let Some(facts) = this.facts.as_mut()
                        && facts.session != read
                    {
                        facts.session = read;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        }));
    }

    /// Reads details for the current opening attempt if Session info is
    /// visible and hasn't loaded them yet. This covers a session that
    /// opened after the popover or reopened after a mode switch.
    fn follow_facts(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let live = session.read(cx);
        let opening = (session.entity_id(), live.opening());
        if live.link().is_some() && self.facts_for != Some(opening) {
            self.load(cx);
        }
    }

    pub fn session(&self) -> Option<&Entity<LiveSession>> {
        self.session.as_ref()
    }

    /// Returns the input for `field` in tests.
    #[cfg(test)]
    pub fn field(&self, field: Field) -> Entity<InputState> {
        self.fields
            .iter()
            .find(|(kind, _)| *kind == field)
            .map(|(_, input)| input.clone())
            .unwrap()
    }

    /// Returns the details from the last time the popover opened.
    pub fn facts(&self) -> Option<&Facts> {
        self.facts.as_ref()
    }

    /// Reloads session details off the UI thread when the popover opens.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Some((details, dir, opening)) = self.session.as_ref().and_then(|session| {
            let live = session.read(cx);
            let link = live.link()?;
            Some((
                link.details.clone(),
                link.info.dir.clone(),
                (session.entity_id(), live.opening()),
            ))
        }) else {
            return;
        };
        self.facts_for = Some(opening);
        let load = cx.background_spawn(async move {
            Facts {
                session: details.session(),
                mcp: details.mcp(),
                skills: details.skills(),
                indexes: details.indexes(),
                notes: KeptNotes::new(&dir).list(),
            }
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let facts = load.await;
            this.update(cx, |this, cx| {
                this.facts = Some(facts);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Removes the kept note `id`. A running session removes it itself, so
    /// its agents are told, and the note leaves the list at once. Otherwise
    /// it goes from the session folder `dir`, off the UI thread, and the list
    /// shows the notes the folder holds then. Why it couldn't is told in a
    /// notification.
    fn remove_note(
        this: &Entity<Self>,
        dir: Option<PathBuf>,
        id: u32,
        window: &mut Window,
        cx: &mut App,
    ) {
        let running = this
            .read(cx)
            .session
            .clone()
            .filter(|session| session.read(cx).is_running());
        if let Some(session) = running {
            run(&session, &format!("/notes remove {id}"), window, cx);
            this.update(cx, |this, cx| {
                if let Some(Ok(notes)) = this.facts.as_mut().map(|facts| &mut facts.notes) {
                    notes.retain(|note| note.id != id);
                }
                cx.notify();
            });
            return;
        }
        let Some(dir) = dir else {
            return;
        };
        let removing = cx.background_spawn(async move {
            let notes = KeptNotes::new(&dir);
            (notes.remove(id), notes.list())
        });
        let this = this.clone();
        window
            .spawn(cx, async move |cx| {
                let (removed, notes) = removing.await;
                cx.update(|window, cx| {
                    if let Err(why) = removed {
                        window.push_notification(Notification::error(curly(&why)), cx);
                    }
                    this.update(cx, |this, cx| {
                        if let Some(facts) = this.facts.as_mut() {
                            facts.notes = notes;
                        }
                        cx.notify();
                    });
                })
                .ok();
            })
            .detach();
    }

    /// Shows `preview` and `facts` without a live session. The controls
    /// send nothing.
    pub fn set_preview(
        &mut self,
        preview: Preview,
        facts: Facts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview = Some(preview);
        self.facts = Some(facts);
        self.sync_fields(window, cx);
        cx.notify();
    }

    /// Returns the session details or the preview details if there's no
    /// session.
    fn about(&self, cx: &App) -> Option<About> {
        if let Some(session) = &self.session {
            let live = session.read(cx);
            return Some(About {
                title: live.title().to_string(),
                mode: live.mode(),
                workspace: live.workspace().cloned(),
                id: live.id().map(|id| id.to_string()).unwrap_or_default(),
                dir: live.link().map(|link| link.info.dir.clone()),
                reading: live.reading().clone(),
            });
        }
        self.preview.as_ref().map(|preview| About {
            title: preview.title.clone(),
            mode: preview.mode,
            workspace: preview.workspace.clone(),
            id: preview.id.clone(),
            dir: preview.dir.clone(),
            reading: preview.reading.clone(),
        })
    }

    /// The fields show the session's settings, but for the one being
    /// typed in.
    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reading = self.reading(cx);
        for (field, input) in &self.fields {
            if input.read(cx).focus_handle(cx).is_focused(window) {
                continue;
            }
            let value = field.value(&reading);
            if input.read(cx).value() != value.as_str() {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
    }

    fn reading(&self, cx: &App) -> Arc<Reading> {
        self.about(cx)
            .map(|about| about.reading)
            .unwrap_or_default()
    }

    fn apply(&mut self, field: Field, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        match field_command(field, value, field.current(&self.reading(cx))) {
            Ok(Some(command)) => run(&session, &command, window, cx),
            Ok(None) => {}
            Err(why) => self.set_error(field, Some(why), cx),
        }
    }

    /// Shows why what's typed in `field` can't be taken, or nothing.
    fn set_error(&mut self, field: Field, error: Option<String>, cx: &mut Context<Self>) {
        let error = error.map(SharedString::from);
        if self.errors.get(&field) != error.as_ref() {
            match error {
                Some(error) => self.errors.insert(field, error),
                None => self.errors.remove(&field),
            };
            cx.notify();
        }
    }

    /// Returns the validation error for `field` in tests.
    #[cfg(test)]
    pub fn error(&self, field: Field) -> Option<&SharedString> {
        self.errors.get(&field)
    }

    fn send(&self, command: String, window: &mut Window, cx: &mut App) {
        if let Some(session) = &self.session {
            run(session, &command, window, cx);
        }
    }

    /// Sends the command that sets the context window of `model` to `size`,
    /// while the session's status still offers that. The main agent's model
    /// is still `model` then, and `size` one of its sizes other than the one
    /// it has.
    fn choose_window(&self, model: &str, size: usize, window: &mut Window, cx: &mut App) {
        let Some(setting) = self.reading(cx).settings.chatgpt_window.clone() else {
            return;
        };
        if setting.model == model
            && setting.tokens != size
            && window_sizes(&setting).contains(&size)
        {
            self.send(window_command(&setting, size), window, cx);
        }
    }

    /// Sends `command` to set `control` to `value` and displays it
    /// immediately.
    fn choose(
        &mut self,
        control: &'static str,
        value: String,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.held.retain(|held| held.control != control);
        let expires = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            this.update(cx, |this, cx| {
                this.held.retain(|held| held.control != control);
                cx.notify();
            })
            .ok();
        });
        let before = current(control, &self.reading(cx).settings);
        self.held.push(Held {
            control,
            value,
            before,
            _expires: expires,
        });
        self.send(command, window, cx);
        cx.notify();
    }

    /// Shows the session's keep-warm setting and the timer menu options
    /// for changing it in this session.
    fn keep_warm(&self, reading: &Reading, cx: &mut Context<Self>) -> AnyElement {
        let cache = &reading.cache;
        let times = crate::figures::Times::of(cx);
        let state = crate::cache_timer::keep_warm_state(cache, crate::figures::now_ms(), &times);
        let waits = cache.keep_warm.is_some_and(|kept| kept.waits);
        let choices = crate::cache_timer::keep_warm_choices(cache.keep_warm.is_some())
            .iter()
            .map(|(id, name, command)| {
                Button::new(*id)
                    .outline()
                    .xsmall()
                    .label(*name)
                    .disabled(self.session.is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.send(command.to_string(), window, cx)
                    }))
            });
        // Where keep-warm was set, and whether it waits, are in the state's
        // tooltip, so turning it on or off adds no lines.
        let tip = cache.keep_warm.map(|kept| {
            let origin = crate::cache_timer::keep_warm_origin(&kept);
            if waits {
                let words = arko::cache_timer::KEEP_WARM_WAITS.replace('\'', "’");
                format!("{origin} {words}")
            } else {
                origin.to_string()
            }
        });
        v_flex()
            .id("keep-warm")
            .test_support()
            .gap_1()
            .child(
                div()
                    .id("keep-warm-state")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(state.clone())
                    .when_some(tip.clone(), |this, tip| this.aria_description(tip))
                    .child(state)
                    .when_some(tip, |this, tip| {
                        this.managed_tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                .build(window, cx)
                        })
                    }),
            )
            .child(h_flex().gap_2().flex_wrap().children(choices))
            .into_any_element()
    }
}

/// A label and its value, in the info's two columns, or the label above
/// its value in a narrow window.
fn row(narrow: bool, label: &'static str, value: impl IntoElement, cx: &App) -> Div {
    let label = div()
        .flex_none()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(label);
    let value = div().min_w_0().text_sm().child(value);
    if narrow {
        return v_flex().gap_0p5().pb_1().child(label).child(value);
    }
    h_flex()
        .items_start()
        .gap_3()
        .min_h(rems(1.75))
        .child(label.w(rems(8.5)).pt(rems(0.25)))
        .child(value.flex_1())
}

/// Windows narrower than this put each label above its value.
const NARROW_BELOW: Pixels = px(480.);

/// A group's heading.
fn heading(text: &'static str, cx: &App) -> Div {
    div()
        .pt_2()
        .text_xs()
        .font_medium()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// Displays a path with a button to open it in the file manager.
/// Abbreviates paths under the home folder.
fn path_value(id: &'static str, path: &Path, cx: &App) -> Div {
    let shown = shown_folder(path, cx.global::<HomeFolder>().0.as_deref());
    let reveal: PathBuf = path.to_path_buf();
    h_flex()
        .gap_1()
        .min_w_0()
        .child(div().min_w_0().truncate().child(shown))
        .child(
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(IconName::FolderOpen)
                .tooltip("Show in the file manager")
                .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
        )
}

impl Render for SessionInfo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // As wide as the window allows, with a margin.
        let viewport = window.viewport_size();
        let narrow = viewport.width < NARROW_BELOW;
        let width = (window.rem_size() * 28.).min(viewport.width - window.rem_size() * 2.);
        let Some(About {
            title,
            mode,
            workspace,
            id,
            dir,
            reading,
        }) = self.about(cx)
        else {
            return v_flex()
                .id("session-info")
                .test_support()
                .w(width)
                .text_sm()
                .child("No session is open.");
        };
        let agent = mode == Mode::Agent;
        let started = reading.models.started;
        let working = self
            .session
            .as_ref()
            .is_some_and(|session| session.read(cx).is_working());
        let settings = reading.settings.clone();
        // A choice is held until the status says anything new of it.
        self.held
            .retain(|held| current(held.control, &settings) == held.before);
        let held: Vec<(&'static str, String)> = self
            .held
            .iter()
            .map(|held| (held.control, held.value.clone()))
            .collect();
        let shown = move |control: &'static str| {
            held.iter()
                .find(|(held, _)| *held == control)
                .map(|(_, value)| value.clone())
                .or_else(|| current(control, &settings))
                .unwrap_or_default()
        };
        let settings = reading.settings.clone();
        let facts = self.facts.clone();
        let keep_warm = self.keep_warm(&reading, cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let view = cx.entity().downgrade();
        let choose = move |control: &'static str, value: &str, command: String| {
            let (view, value) = (view.clone(), value.to_string());
            move |window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.choose(control, value.clone(), command.clone(), window, cx)
                })
                .ok();
            }
        };
        let danger = theme.danger;
        let input = |field: Field, this: &Self| {
            let error = this.errors.get(&field).cloned();
            this.fields
                .iter()
                .find(|(kind, _)| *kind == field)
                .map(|(_, input)| Input::new(input).small().w(rems(6.)))
                .map(|input| {
                    // A field's error is in a bubble over the rows below,
                    // so it comes and goes without moving them.
                    div()
                        .relative()
                        // Enter applies the field, and the info stays open.
                        .on_action(|_: &gpui_kit::base::actions::Confirm, _, _| {})
                        .child(input)
                        .when_some(error, |this, error| {
                            this.child(crate::settings_page::fields::error_bubble(
                                field.error_id(),
                                error,
                                false,
                                cx,
                            ))
                        })
                })
        };

        let main_model = facts
            .as_ref()
            .map(|facts| facts.session.main.shown.clone())
            .filter(|shown| !shown.is_empty())
            .unwrap_or_else(|| reading.models.banner_model.clone());
        let workers_model = facts
            .as_ref()
            .and_then(|facts| facts.session.workers.as_ref())
            .map(|workers| workers.model.shown.clone())
            .or_else(|| {
                (reading.models.has_workers && !reading.models.banner_workers.is_empty())
                    .then(|| reading.models.banner_workers.clone())
            });
        let compacts = facts
            .as_ref()
            .is_some_and(|facts| facts.session.handover.main_compacts);

        let switch = |id: &'static str,
                      label: &'static str,
                      locked: bool,
                      on_cmd: String,
                      off_cmd: String| {
            let apply_on = choose(id, "on", on_cmd);
            let apply_off = choose(id, "off", off_cmd);
            Switch::new(id)
                .small()
                .accessibility_label(label)
                .checked(shown(id) == "on")
                .disabled(locked)
                .when(locked, |this| this.tooltip(FIXED))
                .on_click(move |checked, window, cx| {
                    if *checked {
                        apply_on(window, cx)
                    } else {
                        apply_off(window, cx)
                    }
                })
        };

        let project = {
            let choose = ProjectFiles::ALL.map(|files| {
                choose(
                    "project-instructions",
                    files.name(),
                    format!("/project-instructions {}", files.name()),
                )
            });
            let current = ProjectFiles::ALL
                .into_iter()
                .find(|files| files.name() == shown("project-instructions"))
                .unwrap_or(settings.project_instructions);
            ToggleGroup::new("project-instructions")
                .segmented()
                .small()
                .children(ProjectFiles::ALL.map(|files| {
                    Toggle::new(files.name())
                        .label(match files {
                            ProjectFiles::One => "AGENTS.md, else CLAUDE.md",
                            ProjectFiles::Both => "Both",
                            ProjectFiles::Off => "Neither",
                        })
                        .checked(files == current)
                }))
                .on_click(move |checks, window, cx| {
                    if let Some(ix) =
                        clicked(checks, ProjectFiles::ALL.map(|files| files == current))
                    {
                        choose[ix](window, cx)
                    }
                })
        };

        let worker_models = {
            let choose = ModelChoice::ALL
                .map(|choice| choose("worker-models", choice.name(), choice.command()));
            let current = ModelChoice::ALL
                .into_iter()
                .find(|choice| choice.name() == shown("worker-models"))
                .unwrap_or(settings.worker_models);
            ToggleGroup::new("worker-models")
                .segmented()
                .small()
                .children(ModelChoice::ALL.map(|choice| {
                    Toggle::new(SharedString::from(format!(
                        "worker-models-{}",
                        choice.name()
                    )))
                    .label(short_choice(choice))
                    .tooltip(labelled_note(&curly(choice.label()), models_note(choice)))
                    .checked(choice == current)
                }))
                .on_click(move |checks, window, cx| {
                    if let Some(ix) =
                        clicked(checks, ModelChoice::ALL.map(|choice| choice == current))
                    {
                        choose[ix](window, cx)
                    }
                })
        };
        let worker_billing = {
            let choose = WorkerBilling::ALL
                .map(|billing| choose("worker-billing", billing.name(), billing.command()));
            let current = WorkerBilling::ALL
                .into_iter()
                .find(|billing| billing.name() == shown("worker-billing"))
                .unwrap_or(settings.worker_billing);
            ToggleGroup::new("worker-billing")
                .segmented()
                .small()
                .children(WorkerBilling::ALL.map(|billing| {
                    Toggle::new(SharedString::from(format!(
                        "worker-billing-{}",
                        billing.name()
                    )))
                    .label(billing.label())
                    .when_some(billing_note(billing), |this, note| {
                        this.tooltip(labelled_note(billing.label(), Some(note)))
                    })
                    .checked(billing == current)
                }))
                .on_click(move |checks, window, cx| {
                    if let Some(ix) =
                        clicked(checks, WorkerBilling::ALL.map(|billing| billing == current))
                    {
                        choose[ix](window, cx)
                    }
                })
        };
        // When tools can change, show the current or pending selection and
        // explain its effect. Arko accepts changes only between turns. Use
        // session status for both the selection and the explanation
        // because a `/tools` command can change them too.
        let tools_view = cx.entity().downgrade();
        let tools = settings.tools.as_ref().map(|status| {
            let choose = Tools::ALL.map(|tools| {
                let (view, command) = (tools_view.clone(), format!("/tools {}", tools.name()));
                move |window: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| this.send(command.clone(), window, cx))
                        .ok();
                }
            });
            let current = status.chosen();
            let group = ToggleGroup::new("tools")
                .segmented()
                .small()
                .disabled(working)
                .children(Tools::ALL.map(|tools| {
                    // The tooltip is the toggle's accessible name too, so it
                    // starts with the label.
                    let tip = if working {
                        Some(TOOLS_AFTER_TURN)
                    } else {
                        tools_note(tools)
                    };
                    Toggle::new(SharedString::from(format!("tools-{}", tools.name())))
                        .label(tools_label(tools))
                        .checked(tools == current)
                        .when_some(tip, |this, tip| {
                            this.tooltip(labelled_note(tools_label(tools), Some(tip.into())))
                        })
                }))
                .on_click(move |checks, window, cx| {
                    if let Some(ix) = clicked(checks, Tools::ALL.map(|tools| tools == current)) {
                        choose[ix](window, cx)
                    }
                });
            // Once the conversation has started, the line says what a change
            // does in this session, the same whichever tools are chosen and
            // while a change waits, so the row keeps its height. Arko's word
            // on the choice and any change waiting is the line's tooltip and
            // accessible description.
            let about = status.current.map(|_| {
                if status.new_only {
                    TOOLS_NEW_ONLY
                } else {
                    TOOLS_CHANGE
                }
            });
            let detail = curly(&status.about);
            v_flex()
                .gap_1()
                .child(group)
                .when_some(about, |this, about| {
                    this.child(
                        div()
                            .id("tools-about")
                            .test_support()
                            .role(Role::Label)
                            .aria_label(about)
                            .aria_description(detail.clone())
                            .text_xs()
                            .text_color(muted)
                            .child(about)
                            .managed_tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(detail.clone())
                                    .build(window, cx)
                            }),
                    )
                })
        });
        let worker_depth = {
            let depths: [u32; workers::MAX_DEPTH as usize] =
                std::array::from_fn(|ix| ix as u32 + 1);
            let choose = depths.map(|depth| {
                choose(
                    "worker-depth",
                    &depth.to_string(),
                    workers::depth_command(depth),
                )
            });
            let current = depths
                .into_iter()
                .find(|depth| depth.to_string() == shown("worker-depth"))
                .unwrap_or(settings.worker_depth);
            ToggleGroup::new("worker-depth")
                .segmented()
                .small()
                .children(depths.map(|depth| {
                    // The tooltip is the toggle's accessible name too.
                    Toggle::new(SharedString::from(format!("worker-depth-{depth}")))
                        .label(depth.to_string())
                        .tooltip(labelled_note(&depth.to_string(), Some(depth_about())))
                        .checked(depth == current)
                }))
                .on_click(move |checks, window, cx| {
                    if let Some(ix) = clicked(checks, depths.map(|depth| depth == current)) {
                        choose[ix](window, cx)
                    }
                })
        };

        // For OpenAI models with a ChatGPT login, Arko can increase the
        // main agent's context window even during a turn. Use the sizes
        // from `/settings` and explain the effect. Show the current size
        // from session status.
        let window_view = cx.entity().downgrade();
        let context_window = settings.chatgpt_window.clone().map(|setting| {
            let sizes = window_sizes(&setting);
            let about = window_about(&setting);
            let shown = handover_value(setting.tokens);
            let (model, tokens) = (setting.model.clone(), setting.tokens);
            let choose = Button::new("context-window")
                .outline()
                .small()
                .w(rems(6.))
                .dropdown_caret(true)
                .label(shown.clone())
                .accessibility_label(format!("Context window, {shown}"))
                .dropdown_menu(move |mut menu, _, _| {
                    for size in &sizes {
                        let (view, model, size) = (window_view.clone(), model.clone(), *size);
                        menu = menu.item(
                            PopupMenuItem::new(handover_value(size))
                                .checked(size == tokens)
                                .on_click(move |_, window, cx| {
                                    view.update(cx, |this, cx| {
                                        this.choose_window(&model, size, window, cx)
                                    })
                                    .ok();
                                }),
                        );
                    }
                    menu
                });
            // Close any menu opened for the previous context window. Its sizes
            // and check mark are stale.
            let status = SharedString::from(format!(
                "context-window-of-{}-{}",
                setting.model, setting.tokens
            ));
            v_flex()
                .gap_1()
                .child(h_flex().id(status).child(choose))
                .child(
                    div()
                        .id("context-window-about")
                        .test_support()
                        .text_xs()
                        .text_color(muted)
                        .child(about),
                )
        });
        // The window's own row says how big it is.
        let of_window = reading.context_window.filter(|_| context_window.is_none());

        let mut body = v_flex().gap_1();
        // Where it works, and on what.
        body = body
            .child(heading("Session", cx))
            .when_some(workspace.filter(|_| agent), |this, folder| {
                this.child(row(
                    narrow,
                    "Folder",
                    path_value("reveal-folder", &folder, cx),
                    cx,
                ))
            })
            .child(row(narrow, "Mode", mode.label(), cx))
            .child(row(narrow, "Model", main_model, cx))
            .when_some(workers_model.filter(|_| agent), |this, model| {
                this.child(row(narrow, "Workers’ model", model, cx))
            });
        // When the agents hand over.
        body = body
            .child(heading(if agent { "Handover" } else { "Context" }, cx))
            .child(row(
                narrow,
                if compacts {
                    "Main agent compacts at"
                } else if agent {
                    "Main agent"
                } else {
                    "Summarizes at"
                },
                h_flex()
                    .gap_2()
                    .children(input(Field::HandoverMain, self))
                    .when_some(of_window, |this, window| {
                        this.child(
                            div()
                                .id("main-of-window")
                                .test_support()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("of {}", crate::figures::tokens(window))),
                        )
                    }),
                cx,
            ))
            .when(agent && reading.models.has_workers, |this| {
                let model_size = facts.as_ref().and_then(|facts| {
                    workers_model_size(
                        &facts.session.handover,
                        reading.settings.workers_handover_at,
                    )
                });
                this.child(row(
                    narrow,
                    "Workers",
                    h_flex()
                        .gap_2()
                        .children(input(Field::HandoverWorkers, self))
                        .when_some(model_size, |this, size| {
                            this.child(
                                div()
                                    .id("workers-model-size")
                                    .test_support()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(size),
                            )
                        }),
                    cx,
                ))
            })
            .when_some(context_window, |this, context_window| {
                this.child(row(narrow, "Context window", context_window, cx))
            });
        // After an agent's settings, or a chat's context.
        let mut keep_warm = Some(keep_warm);
        let prompt_cache = |body: Div, keep_warm: AnyElement, cx: &App| {
            body.child(heading("Prompt cache", cx))
                .child(row(narrow, "Keep warm", keep_warm, cx))
        };
        if agent {
            body = body
                .child(heading("Settings", cx))
                .child(row(
                    narrow,
                    "Outside access",
                    switch(
                        "outside-access",
                        "Outside access",
                        false,
                        "/outside on".into(),
                        "/outside off".into(),
                    ),
                    cx,
                ))
                .child(row(
                    narrow,
                    "Background after",
                    h_flex().children(input(Field::BackgroundAfter, self)),
                    cx,
                ))
                .child(row(
                    narrow,
                    monitors::NAME,
                    // The field says the setting, and how long auto lasts
                    // now goes beside it, so the row keeps its height
                    // whatever is typed. Settings says what it does.
                    h_flex()
                        .gap_2()
                        .children(input(Field::MonitorWakes, self))
                        .when_some(
                            settings
                                .monitor_wakes_within
                                .filter(|_| settings.monitor_wakes == Wakes::Auto),
                            |this, within| {
                                this.child(
                                    div()
                                        .id("monitor-wakes-now")
                                        .test_support()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(format!("now {}", background_value(within))),
                                )
                            },
                        ),
                    cx,
                ))
                .child(row(
                    narrow,
                    "Text replies",
                    switch(
                        "text-replies",
                        "Text replies",
                        started,
                        "/text-replies on".into(),
                        "/text-replies off".into(),
                    ),
                    cx,
                ))
                .when_some(tools, |this, tools| {
                    this.child(row(narrow, "Tools", tools, cx))
                })
                .child(row(
                    narrow,
                    "Claude Code compaction",
                    switch(
                        "cc-compact",
                        "Claude Code compaction",
                        started,
                        "/cc-compact on".into(),
                        "/cc-compact off".into(),
                    ),
                    cx,
                ))
                .child(row(
                    narrow,
                    "Project instructions",
                    v_flex()
                        .gap_1()
                        .child(project)
                        // The options say which files. Once the conversation
                        // has started, a change waits for the next one.
                        .when(started, |this| {
                            this.child(
                                div()
                                    .id("project-instructions-about")
                                    .test_support()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("From the next conversation."),
                            )
                        })
                        .when(reading.models.has_workers, |this| {
                            this.child(
                                h_flex()
                                    .gap_2()
                                    .text_xs()
                                    .child(switch(
                                        "project-workers",
                                        "Workers get the project’s instructions too",
                                        false,
                                        "/project-instructions workers on".into(),
                                        "/project-instructions workers off".into(),
                                    ))
                                    .child("Workers get them too"),
                            )
                        }),
                    cx,
                ));
            if reading.models.has_workers {
                // A row says the same whichever value is chosen, or nothing,
                // so it keeps its height. What a choice means is in its
                // tooltip and accessible name.
                let cap = settings
                    .worker_retry_cap
                    .unwrap_or(workers::DEFAULT_RETRY_CAP);
                let budget = settings.api_budget.unwrap_or(workers::DEFAULT_BUDGET);
                let tipped = |switch: Switch, label: &str, tip: String| {
                    switch
                        .accessibility_label(labelled_note(label, Some(tip.clone())))
                        .tooltip(tip)
                };
                body = body
                    .child(row(
                        narrow,
                        workers::MODELS_NAME,
                        v_flex().gap_1().child(worker_models).child(
                            div()
                                .id("worker-models-about")
                                .test_support()
                                .text_xs()
                                .text_color(muted)
                                .child(applies_to_next_worker()),
                        ),
                        cx,
                    ))
                    .child(row(
                        narrow,
                        workers::BILLING_NAME,
                        v_flex().gap_1().child(worker_billing).child(
                            div()
                                .id("worker-billing-about")
                                .test_support()
                                .text_xs()
                                .text_color(muted)
                                .child(applies_to_next_worker()),
                        ),
                        cx,
                    ))
                    .child(row(
                        narrow,
                        workers::BUDGET_NAME,
                        h_flex().child(tipped(
                            switch(
                                "api-budget",
                                workers::BUDGET_NAME,
                                false,
                                workers::budget_command(true),
                                workers::budget_command(false),
                            ),
                            workers::BUDGET_NAME,
                            budget_about(Some(budget)),
                        )),
                        cx,
                    ))
                    .child(row(narrow, workers::DEPTH_NAME, worker_depth, cx))
                    .child(row(
                        narrow,
                        workers::RETRY_CAP_NAME,
                        h_flex().child(tipped(
                            switch(
                                "worker-retry-cap",
                                workers::RETRY_CAP_NAME,
                                false,
                                workers::retry_cap_command(true),
                                workers::retry_cap_command(false),
                            ),
                            workers::RETRY_CAP_NAME,
                            curly(&workers::retry_cap_about(Some(cap))),
                        )),
                        cx,
                    ))
                    .child(row(
                        narrow,
                        workers::COPIES_NAME,
                        h_flex().child(tipped(
                            switch(
                                "message-copies",
                                workers::COPIES_NAME,
                                false,
                                workers::copies_command(true),
                                workers::copies_command(false),
                            ),
                            workers::COPIES_NAME,
                            copies_about(true),
                        )),
                        cx,
                    ));
            }
            if let Some(keep_warm) = keep_warm.take() {
                body = prompt_cache(body, keep_warm, cx);
            }
            // What the agents have besides their own tools.
            body = body.child(heading("Extensions", cx));
            body = match &facts {
                None => body.child(div().text_xs().text_color(muted).child("Reading…")),
                Some(facts) => body
                    .child(row(
                        narrow,
                        "MCP servers",
                        v_flex().children(mcp_lines(&facts.mcp).into_iter().enumerate().map(
                            |(ix, (line, tools))| {
                                div()
                                    .id(("mcp-server", ix))
                                    .text_sm()
                                    .when_some(tools, |this, tools| {
                                        this.managed_tooltip(move |window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                tools.clone(),
                                            )
                                            .build(window, cx)
                                        })
                                    })
                                    .child(line)
                            },
                        )),
                        cx,
                    ))
                    .child(row(
                        narrow,
                        "Skills",
                        v_flex().children(
                            skills_lines(&facts.skills, cx.global::<HomeFolder>().0.as_deref())
                                .into_iter()
                                .enumerate()
                                .map(|(ix, (name, description, from, path))| {
                                    // Allow single-part rows to wrap. They explain a read error or
                                    // list omitted skills.
                                    let alone = [&name, &description, &from]
                                        .iter()
                                        .filter(|part| !part.is_empty())
                                        .count()
                                        == 1;
                                    let fit = move |part: Div| {
                                        if alone {
                                            part.flex_1().min_w_0()
                                        } else {
                                            part.flex_none()
                                        }
                                    };
                                    h_flex()
                                        .gap_2()
                                        .text_sm()
                                        .when(!name.is_empty(), |this| {
                                            this.child(fit(div()).child(name))
                                        })
                                        .when(!description.is_empty(), |this| {
                                            this.child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(description),
                                            )
                                        })
                                        .when(!from.is_empty(), |this| {
                                            this.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    // A long folder loses its
                                                    // leading folders first.
                                                    .when(!alone, |this| {
                                                        this.min_w_0()
                                                            .max_w(relative(0.4))
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .text_ellipsis_start()
                                                    })
                                                    .map(fit)
                                                    .id(("skill-folder", ix))
                                                    .when_some(path, |this, path| {
                                                        this.managed_tooltip(move |window, cx| {
                                                            gpui_kit::component::tooltip::Tooltip::new(
                                                                path.clone(),
                                                            )
                                                            .build(window, cx)
                                                        })
                                                    })
                                                    .child(from),
                                            )
                                        })
                                }),
                        ),
                        cx,
                    ))
                    .child(row(
                        narrow,
                        "Indexes",
                        indexes_text(&facts.indexes).unwrap_or_else(|| "None".to_string()),
                        cx,
                    )),
            };
        }
        if let Some(keep_warm) = keep_warm.take() {
            body = prompt_cache(body, keep_warm, cx);
        }
        // Show the main agent's notes if any exist or the file can't be
        // read.
        if let Some(notes) = facts.as_ref().map(|facts| &facts.notes)
            && !matches!(notes, Ok(list) if list.is_empty())
        {
            body = body.child(heading("Kept notes", cx));
            body = match notes {
                Err(why) => body.child(
                    div()
                        .id("kept-notes-error")
                        .test_support()
                        .text_sm()
                        .text_color(danger)
                        .child(curly(why)),
                ),
                Ok(list) => {
                    let info = cx.entity();
                    body.children(list.iter().map(|note| {
                        let (info, dir, id) = (info.clone(), dir.clone(), note.id);
                        h_flex()
                            .id(("kept-note", id))
                            .test_support()
                            .items_start()
                            .gap_2()
                            .py_1()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(div().text_sm().child(note.text.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(note_audience(note)),
                                    ),
                            )
                            .child(
                                Button::new(("remove-note", id))
                                    .ghost()
                                    .xsmall()
                                    .label("Remove")
                                    .accessibility_label(format!("Remove kept note {id}"))
                                    .on_click(move |_, window, cx| {
                                        SessionInfo::remove_note(&info, dir.clone(), id, window, cx)
                                    }),
                            )
                    }))
                }
            };
        }
        // Where it's kept.
        body = body
            .child(heading("Storage", cx))
            .child(row(
                narrow,
                "Session ID",
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .child(id.clone()),
                    )
                    .child(
                        Clipboard::new("copy-session-id")
                            .value(id)
                            .tooltip("Copy the session ID")
                            .accessibility_label("Copy the session ID"),
                    ),
                cx,
            ))
            .when_some(dir, |this, dir| {
                this.child(row(
                    narrow,
                    "Data folder",
                    path_value("reveal-data", &dir, cx),
                    cx,
                ))
            });

        // Scroll when the content exceeds 80% of the window height.
        let tallest = viewport.height * 0.8;
        v_flex()
            .id("session-info")
            .test_support()
            .w(width)
            .max_h(tallest)
            .overflow_y_scroll()
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_medium()
                    .truncate()
                    .child(title),
            )
            .child(body.flex_none())
    }
}

/// Returns the first newly checked toggle. Clicking the current choice
/// selects nothing.
fn clicked<const N: usize>(after: &[bool], before: [bool; N]) -> Option<usize> {
    (0..N).find(|ix| after.get(*ix).copied().unwrap_or(false) && !before[*ix])
}

/// Formats one line per MCP server. Examples include "files, 4 tools",
/// "web, didn’t start (…)", and "figma, stopped by the agent". Marks
/// servers added by an agent and includes tool names for each tooltip.
pub fn mcp_lines(mcp: &McpFacts) -> Vec<(String, Option<String>)> {
    use arko::details::McpState;
    let mut lines: Vec<(String, Option<String>)> = mcp
        .servers
        .iter()
        .map(|server| {
            let (mut line, tip) = match (&server.state, &server.tools) {
                (McpState::Starting, _) => (format!("{}, starting", server.name), None),
                (McpState::StoppedByAgent, _) => {
                    (format!("{}, stopped by the agent", server.name), None)
                }
                (McpState::Stopped, _) => (format!("{}, stopped", server.name), None),
                (_, Err(why)) | (McpState::Failed(why), _) => (
                    format!("{}, didn’t start ({})", server.name, curly(why)),
                    None,
                ),
                (_, Ok(tools)) => (
                    format!(
                        "{}, {}",
                        server.name,
                        crate::figures::plural(tools.len(), "tool", "tools")
                    ),
                    (!tools.is_empty()).then(|| tools.join(", ")),
                ),
            };
            if let Some(added) = &server.added {
                line.push_str(&format!(
                    ", added by the agent {}",
                    added.added.with_timezone(&chrono::Local).format("%-d %b")
                ));
            }
            (line, tip)
        })
        .collect();
    lines.extend(mcp.notes.iter().map(|note| (note.clone(), None)));
    if lines.is_empty() {
        lines.push(("None".to_string(), None));
    }
    lines
}

/// Lists skills by name in the format used by `/skills`. Each row shows
/// the name, a one-line description, and the source in muted text (`built
/// in` or a folder with `home` abbreviated to `~`). The muted text also
/// indicates whether the skill always loads. The tooltip gives its
/// location. Excluded built-in skills share a separate muted line.
pub fn skills_lines(
    skills: &Result<SkillsFacts, String>,
    home: Option<&Path>,
) -> Vec<(String, String, String, Option<String>)> {
    let skills = match skills {
        Err(why) => {
            return vec![(
                format!("Couldn’t be read ({why})"),
                String::new(),
                String::new(),
                None,
            )];
        }
        Ok(skills) => skills,
    };
    let mut lines: Vec<(String, String, String, Option<String>)> = skills
        .skills
        .iter()
        .map(|skill| {
            let path = skill.path.as_deref().filter(|_| !skill.builtin);
            let mut from = match path {
                _ if skill.builtin => "built in".to_string(),
                // A skill's own folder or file is named as the skill, so the
                // folder it's in is what says where it comes from.
                Some(path) => {
                    let named = path.file_stem().is_some_and(|stem| *stem == *skill.name);
                    shown_folder(path.parent().filter(|_| named).unwrap_or(path), home)
                }
                None => String::new(),
            };
            if skill.always {
                if !from.is_empty() {
                    from.push_str(", ");
                }
                from.push_str("always loaded");
            }
            // Match `/skills` by listing who saved the skill, which models can
            // use it, and whether workers get it.
            for note in crate::backend::extensions::skill_notes(
                skill.added.as_ref(),
                &skill.models,
                skill.workers,
            ) {
                if !from.is_empty() {
                    from.push_str(", ");
                }
                from.push_str(&note);
            }
            let description = skill.description.split_whitespace().collect::<Vec<_>>();
            let full = path.map(|path| shown_folder(path, home));
            (skill.name.clone(), description.join(" "), from, full)
        })
        .collect();
    lines.sort();
    if !skills.builtin_off.is_empty() {
        lines.push((
            String::new(),
            String::new(),
            format!(
                "Built-in skills left out ({})",
                skills.builtin_off.join(", ")
            ),
            None,
        ));
    }
    if lines.is_empty() {
        lines.push(("None".to_string(), String::new(), String::new(), None));
    }
    lines
}

/// Lists workspace indexes on one line like Arko's banner ("arko (code,
/// monitored), docs (docs)"). Returns `None` if there are no indexes.
pub fn indexes_text(indexes: &[IndexFacts]) -> Option<String> {
    if indexes.is_empty() {
        return None;
    }
    let mut text = indexes
        .iter()
        .map(index_text)
        .collect::<Vec<_>>()
        .join(", ");
    let needs_key = indexes.iter().any(|index| {
        index
            .embeddings
            .as_ref()
            .is_some_and(|embeddings| embeddings.needs_key)
    });
    if needs_key {
        text.push_str(" · semantic search needs VOYAGE_API_KEY");
    }
    Some(text)
}

/// Formats the index name and kind as in the banner. Includes "lexical"
/// for keyword-only search and indicates whether this or another Arko
/// instance keeps the index current.
fn index_text(index: &IndexFacts) -> String {
    let lexical = if index.embeddings.is_some() {
        ""
    } else {
        ", lexical"
    };
    let monitored = match index.watch {
        IndexWatch::Here => ", monitored",
        IndexWatch::Elsewhere => ", monitored by another Arko",
        _ => "",
    };
    format!(
        "{} ({}{lexical}{monitored})",
        index.name,
        index.kind.as_str()
    )
}

#[cfg(test)]
mod tests {
    use super::{
        Field, background_value, clicked, field_command, handover_value, index_text, indexes_text,
        mcp_lines, shown_folder, skills_lines, window_command, window_sizes, workers_model_size,
    };
    use arko::details::{
        IndexEmbeddings, IndexFacts, IndexKind, IndexWatch, McpFacts, McpServerFacts, SkillFacts,
        SkillsFacts,
    };
    use std::path::{Path, PathBuf};

    /// Match the context window sizes in Arko's `/settings` from the
    /// model's default to its maximum. Each choice sends
    /// `/context-window` for that model. The extremes send `default` and
    /// `max`.
    #[test]
    fn the_context_windows_sizes_are_arkos_steps() {
        use arko::remote::WindowSetting;

        let window = |default, max| WindowSetting {
            model: "gpt-6.2-astra".into(),
            tokens: default,
            default,
            max,
        };
        let astra = window(272_000, 872_000);
        assert_eq!(
            window_sizes(&astra),
            [
                272_000, 300_000, 400_000, 500_000, 600_000, 700_000, 800_000, 872_000
            ]
        );
        assert_eq!(
            window_sizes(&window(500_000, 872_000)),
            [500_000, 600_000, 700_000, 800_000, 872_000]
        );
        let commands: Vec<String> = window_sizes(&astra)
            .into_iter()
            .map(|size| window_command(&astra, size))
            .collect();
        assert_eq!(commands[0], "/context-window gpt-6.2-astra default");
        assert_eq!(commands[3], "/context-window gpt-6.2-astra 500k");
        assert_eq!(commands[7], "/context-window gpt-6.2-astra max");
        for command in commands {
            assert!(arko::commands::find(&command).is_some(), "{command}");
        }
    }

    /// New workers inherit the size set for the session's worker model.
    /// Show it next to the workers' size when the two differ.
    #[test]
    fn a_size_for_the_workers_model_shows_beside_the_workers_size() {
        let handover = |model: Option<&str>| arko::details::HandoverFacts {
            main_at: 950_000,
            main_compacts: false,
            workers_at: 300_000,
            workers_compact: false,
            workers_model_size: model.map(str::to_string),
        };
        assert_eq!(
            workers_model_size(&handover(Some("sonnet")), 200_000).as_deref(),
            Some("300k for new workers on sonnet")
        );
        // The workers' size set to the model's, or no size for the model.
        assert_eq!(workers_model_size(&handover(Some("sonnet")), 300_000), None);
        assert_eq!(workers_model_size(&handover(None), 200_000), None);
    }

    #[test]
    fn fields_send_the_terminals_commands() {
        assert_eq!(handover_value(950_000), "950k");
        assert_eq!(handover_value(1_020_000), "1020k");
        assert_eq!(background_value(0), "off");
        assert_eq!(background_value(600), "10m");
        assert_eq!(background_value(3_600), "1h");
        assert_eq!(background_value(90), "90s");
        // Sizes arko capped to what the model leaves room for show whole.
        assert_eq!(handover_value(950_500), "950,500");
        assert_eq!(handover_value(1_234_567), "1,234,567");
        let command = |field, text: &str, current| field_command(field, text, current);
        assert_eq!(
            command(Field::HandoverMain, " 300k ", 950_000),
            Ok(Some("/handover-at main 300k".into()))
        );
        assert_eq!(
            command(Field::HandoverWorkers, "1.2M", 200_000),
            Ok(Some("/handover-at workers 1200k".into()))
        );
        assert_eq!(
            command(Field::BackgroundAfter, "off", 600),
            Ok(Some("/background-after off".into()))
        );
        assert_eq!(command(Field::BackgroundAfter, "  ", 600), Ok(None));
        // What is set already sends nothing, however it's written.
        assert_eq!(command(Field::HandoverMain, "950,500", 950_500), Ok(None));
        assert_eq!(command(Field::BackgroundAfter, "600s", 600), Ok(None));
        // What the session would refuse says why at once.
        assert!(command(Field::HandoverMain, "300", 950_000).is_err());
        assert!(command(Field::HandoverMain, "1.2345k", 950_000).is_err());
        assert!(command(Field::BackgroundAfter, "10 minutes", 600).is_err());
        assert!(command(Field::BackgroundAfter, "2h", 600).is_err());
        // Monitor wakes takes a time up to a day, auto, always, or off.
        assert_eq!(
            command(Field::MonitorWakes, "auto", 7_200),
            Ok(Some("/monitor-wakes auto".into()))
        );
        let auto = super::wakes_number(arko::monitors::Wakes::Auto);
        assert_eq!(command(Field::MonitorWakes, "Auto", auto), Ok(None));
        assert_eq!(
            command(Field::MonitorWakes, "1h", auto),
            Ok(Some("/monitor-wakes 1h".into()))
        );
        assert_eq!(
            command(Field::MonitorWakes, "always", 7_200),
            Ok(Some("/monitor-wakes always".into()))
        );
        assert_eq!(
            command(Field::MonitorWakes, "never", 7_200),
            Ok(Some("/monitor-wakes off".into()))
        );
        assert_eq!(
            command(Field::MonitorWakes, "90m", u64::MAX),
            Ok(Some("/monitor-wakes 90m".into()))
        );
        assert_eq!(command(Field::MonitorWakes, "120m", 7_200), Ok(None));
        assert_eq!(command(Field::MonitorWakes, "Always", u64::MAX), Ok(None));
        assert!(command(Field::MonitorWakes, "25h", 7_200).is_err());
        assert!(command(Field::MonitorWakes, "soon", 7_200).is_err());
        for command in [
            "/handover-at main 300k",
            "/handover-at main 950,500",
            "/background-after off",
            "/monitor-wakes always",
            "/outside on",
            "/text-replies off",
            "/cc-compact on",
            "/project-instructions both",
            "/project-instructions workers on",
        ] {
            assert!(arko::commands::find(command).is_some(), "{command}");
        }
    }

    #[test]
    fn a_click_in_a_group_is_the_toggle_that_changed() {
        assert_eq!(clicked(&[true, true, false], [false, true, false]), Some(0));
        // Clicking the selected choice again changes nothing.
        assert_eq!(clicked(&[false, false, false], [false, true, false]), None);
        assert_eq!(clicked(&[false, true, false], [false, true, false]), None);
    }

    /// What an agent added on 28 Oct 2026, by `path` or in `file`.
    fn added_on_28_oct() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-10-28T12:00:00Z")
            .unwrap()
            .to_utc()
    }

    #[test]
    fn extensions_read_in_a_line_each() {
        use arko::details::McpState;
        let server =
            |name: &str, state: McpState, tools: Result<Vec<String>, String>| McpServerFacts {
                name: name.into(),
                shown: format!("{name}-server"),
                file: PathBuf::from(".mcp.json"),
                tools,
                state,
                ..McpServerFacts::default()
            };
        let mut sentry = server("sentry", McpState::Running, Ok(vec!["issues".into()]));
        sentry.added = Some(arko::agent_added::ServerRecord {
            file: PathBuf::from("/home/ada/src/arko/.arko/mcp.json"),
            name: "sentry".into(),
            session: "2026-10-28-a1b2".into(),
            session_title: None,
            added: added_on_28_oct(),
            why: "Read the crash reports".into(),
            folder: None,
        });
        let mcp = McpFacts {
            servers: vec![
                server(
                    "files",
                    McpState::Running,
                    Ok(vec!["read".into(), "write".into()]),
                ),
                server("empty", McpState::Running, Ok(Vec::new())),
                server(
                    "web",
                    McpState::Failed("its program wasn't found".into()),
                    Err("its program wasn't found".into()),
                ),
                server("figma", McpState::StoppedByAgent, Ok(Vec::new())),
                server("github", McpState::Starting, Ok(Vec::new())),
                sentry,
            ],
            ..McpFacts::default()
        };
        assert_eq!(
            mcp_lines(&mcp),
            [
                ("files, 2 tools".into(), Some("read, write".into())),
                ("empty, 0 tools".into(), None),
                ("web, didn’t start (its program wasn’t found)".into(), None),
                ("figma, stopped by the agent".into(), None),
                ("github, starting".into(), None),
                (
                    "sentry, 1 tool, added by the agent 28 Oct".into(),
                    Some("issues".into())
                ),
            ]
        );
        assert_eq!(mcp_lines(&McpFacts::default()), [("None".into(), None)]);
        let home = Path::new("/home/ada");
        let skill = |name: &str, builtin: bool, replaces: bool| SkillFacts {
            name: name.into(),
            description: format!("What {name}\n  is for."),
            always: false,
            builtin,
            replaces_builtin: replaces.then(|| home.join(".claude/skills").join(name)),
            path: (!builtin).then(|| home.join(".claude/skills").join(name)),
            models: Vec::new(),
            workers: true,
            added: None,
        };
        let facts = |skills, builtin_off: &[&str]| {
            Ok(SkillsFacts {
                skills,
                folders: Vec::new(),
                own_folder: PathBuf::new(),
                builtin_off: builtin_off.iter().map(|name| name.to_string()).collect(),
            })
        };
        let line = |name: &str, description: &str, from: &str| {
            (
                name.to_string(),
                description.to_string(),
                from.to_string(),
                None::<String>,
            )
        };
        assert_eq!(
            skills_lines(&facts(Vec::new(), &[]), Some(home)),
            [line("None", "", "")]
        );
        assert_eq!(
            skills_lines(&Err("no folder".into()), Some(home)),
            [line("Couldn’t be read (no folder)", "", "")]
        );
        // List skills by name. Each line includes a one-line description
        // and the source folder or built-in label. Put omitted built-in
        // skills last.
        let always = SkillFacts {
            always: true,
            ..skill("house-rules", false, false)
        };
        // A skill's own folder is named as it, so the line names the folder
        // that holds it, and the tooltip where the skill is. One renamed for
        // an earlier skill of its name keeps its whole path.
        let renamed = SkillFacts {
            path: Some(home.join(".agents/skills/pdf")),
            ..skill("pdf-2", false, false)
        };
        let skills = shown_folder(&home.join(".claude/skills"), Some(home));
        let folder = |name: &str, from: &str| {
            let path = shown_folder(&home.join(".claude/skills").join(name), Some(home));
            (
                name.to_string(),
                format!("What {name} is for."),
                from.to_string(),
                Some(path),
            )
        };
        let pdf = shown_folder(&home.join(".agents/skills/pdf"), Some(home));
        // As in `/skills`, add who saved it, which models can use it, and
        // that only the main agent gets it.
        let mut notes = skill("release-notes", false, false);
        notes.added = Some(arko::agent_added::SkillRecord {
            path: home.join(".claude/skills/release-notes"),
            scope: arko::agent_added::Scope::User,
            session: "2026-10-28-a1b2".into(),
            session_title: None,
            added: added_on_28_oct(),
            why: "The checklist changed.".into(),
            source: None,
            id: None,
        });
        let quirks = SkillFacts {
            models: vec!["haiku".into(), "cc:haiku".into()],
            ..skill("haiku-quirks", false, false)
        };
        let deploy = SkillFacts {
            workers: false,
            ..skill("deploy", false, false)
        };
        assert_eq!(
            skills_lines(
                &facts(
                    vec![
                        skill("user-facing-prose", true, false),
                        skill("repo-docs-style", false, true),
                        notes,
                        quirks,
                        deploy,
                        always,
                        renamed,
                    ],
                    &["ponytail"]
                ),
                Some(home)
            ),
            [
                folder("deploy", &format!("{skills}, main agent only")),
                folder("haiku-quirks", &format!("{skills}, for haiku and cc:haiku")),
                folder("house-rules", &format!("{skills}, always loaded")),
                (
                    "pdf-2".to_string(),
                    "What pdf-2 is for.".to_string(),
                    pdf.clone(),
                    Some(pdf),
                ),
                folder(
                    "release-notes",
                    &format!("{skills}, added by the agent 28 Oct")
                ),
                folder("repo-docs-style", &skills),
                line(
                    "user-facing-prose",
                    "What user-facing-prose is for.",
                    "built in"
                ),
                line("", "", "Built-in skills left out (ponytail)"),
            ]
        );
        assert_eq!(indexes_text(&[]), None);
    }

    /// The index `name` of `kind`, with embeddings or not, kept current as
    /// `watch` says.
    fn index(name: &str, kind: IndexKind, embedded: bool, watch: IndexWatch) -> IndexFacts {
        let mut index = IndexFacts::new(name, kind, PathBuf::from("/work").join(name));
        index.watch = watch;
        index.embeddings = embedded.then(|| IndexEmbeddings::new("voyage-code-4"));
        index
    }

    #[test]
    fn an_index_reads_as_the_banner_names_it() {
        assert_eq!(
            index_text(&index("arko", IndexKind::Code, true, IndexWatch::Here)),
            "arko (code, monitored)"
        );
        assert_eq!(
            index_text(&index("docs", IndexKind::Docs, false, IndexWatch::Off)),
            "docs (docs, lexical)"
        );
        assert_eq!(
            index_text(&index("arko", IndexKind::Code, true, IndexWatch::Elsewhere)),
            "arko (code, monitored by another Arko)"
        );
        assert_eq!(
            index_text(&index(
                "arko",
                IndexKind::Code,
                true,
                IndexWatch::Failed("no watcher".into())
            )),
            "arko (code)"
        );
    }

    /// Summarize indexes on one line and say when semantic search needs a
    /// key.
    #[test]
    fn the_indexes_read_in_a_line() {
        let arko = index("arko", IndexKind::Code, true, IndexWatch::Here);
        let docs = index("docs", IndexKind::Docs, false, IndexWatch::Off);
        assert_eq!(
            indexes_text(&[arko.clone(), docs.clone()]).as_deref(),
            Some("arko (code, monitored), docs (docs, lexical)")
        );
        let mut keyless = arko;
        if let Some(embeddings) = &mut keyless.embeddings {
            embeddings.needs_key = true;
        }
        assert_eq!(
            indexes_text(&[keyless, docs]).as_deref(),
            Some(
                "arko (code, monitored), docs (docs, lexical) · semantic search needs VOYAGE_API_KEY"
            )
        );
    }
}

#[cfg(test)]
mod view_tests {
    /// Renders Session info once in its own window for a session with
    /// `notes` and no live link.
    fn info_with_notes(
        cx: &mut TestAppContext,
        dir: &std::path::Path,
        notes: Result<Vec<arko::kept_notes::Note>, String>,
        session: Option<Entity<LiveSession>>,
    ) -> (AnyWindowHandle, Entity<super::SessionInfo>) {
        use arko::details::{HandoverFacts, McpFacts, ModelFacts, SessionFacts};
        use gpui_kit::{Bounds, WindowBounds, WindowOptions, px, size};

        struct Card(Entity<super::SessionInfo>);
        impl gpui_kit::Render for Card {
            fn render(
                &mut self,
                _: &mut gpui_kit::Window,
                _: &mut gpui_kit::Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                self.0.clone()
            }
        }

        let model = ModelFacts {
            model: "claude-opus-5-5".into(),
            shown: "claude-opus-5-5".into(),
            effort: arko::Effort::High,
            fast: false,
            cache_1h: false,
        };
        let facts = super::Facts {
            session: SessionFacts {
                id: "s1".into(),
                dir: dir.to_path_buf(),
                workspace: "/work".into(),
                title: None,
                created: chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
                main: model,
                workers: None,
                handover: HandoverFacts {
                    main_at: 950_000,
                    main_compacts: false,
                    workers_at: 200_000,
                    workers_compact: false,
                    workers_model_size: None,
                },
                text_replies: true,
                cc_compact: false,
                project_files: arko::ProjectFiles::One,
                project_workers: None,
                outside: false,
                background_after: 600,
                show_thinking: false,
                hide_thinking: false,
            },
            mcp: McpFacts::default(),
            skills: Err("not read".into()),
            indexes: Vec::new(),
            notes,
        };
        let preview = super::Preview {
            title: "Keep notes".into(),
            mode: crate::backend::Mode::Agent,
            workspace: None,
            id: "s1".into(),
            dir: Some(dir.to_path_buf()),
            reading: Arc::new(Reading::default()),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Default::default(),
                size: size(px(800.), px(1400.)),
            })),
            ..Default::default()
        };
        let (window, info) = cx
            .update(|cx| {
                let mut shown = None;
                let opened = gpui_kit::open_window(options, cx, |window, cx| {
                    let info = cx.new(|cx| {
                        let mut info = super::SessionInfo::new(window, cx);
                        // The session's facts are the preview's.
                        info.set_session(session, window, cx);
                        info.set_preview(preview, facts, window, cx);
                        info
                    });
                    shown = Some(info.clone());
                    cx.new(|_| Card(info))
                });
                opened.map(|(window, _)| (window, shown.unwrap()))
            })
            .unwrap();
        cx.run_until_parked();
        (window, info)
    }

    /// The notes the main agent keeps list with who they are for, each with
    /// Remove, and nothing shows when there are none. A file that can't be
    /// read says why.
    #[gpui_kit::test]
    fn the_info_lists_the_kept_notes_and_removes_one(cx: &mut TestAppContext) {
        use arko::kept_notes::{Audience, KeptNotes};

        start(cx);
        let temp = tempfile::tempdir().unwrap();
        let kept = KeptNotes::new(temp.path());
        let (window, _) = info_with_notes(cx, temp.path(), kept.list(), None);
        let present = |cx: &mut TestAppContext, id: usize| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(("kept-note", id)).is_some()
            })
            .unwrap()
        };
        assert!(!present(cx, 1), "no notes, nothing shows");
        kept.add("Tear the build box down.", Audience::Lead)
            .unwrap();
        kept.add("Use --locked.", Audience::AllWorkers).unwrap();
        let (window, _) = info_with_notes(cx, temp.path(), kept.list(), None);
        let words = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                [1usize, 2].map(|id| window.try_find(("kept-note", id)).is_some())
            })
            .unwrap();
        assert_eq!(words, [true, true]);
        // Removing the first leaves the second, in the file too.
        act(cx, window, |window, cx| {
            window.click(("remove-note", 1usize), cx)
        });
        cx.run_until_parked();
        let left: Vec<u32> = kept.list().unwrap().iter().map(|note| note.id).collect();
        assert_eq!(left, [2]);
        act(cx, window, |window, _| {
            assert!(window.try_find(("kept-note", 1usize)).is_none());
            assert!(window.try_find(("kept-note", 2usize)).is_some());
        });
        // A file that can't be read says so, in Arko's words.
        std::fs::write(temp.path().join("kept-notes.json"), "not json").unwrap();
        let (window, _) = info_with_notes(cx, temp.path(), kept.list(), None);
        act(cx, window, |window, _| {
            assert!(window.try_find("kept-notes-error").is_some());
        });
    }

    /// A running session removes a kept note itself, so that its agents are
    /// told. Remove sends it `/notes remove N`, and the note leaves the list.
    #[gpui_kit::test]
    fn a_running_session_is_sent_the_command_to_remove_a_kept_note(cx: &mut TestAppContext) {
        use arko::kept_notes::{Audience, KeptNotes};

        start(cx);
        let temp = tempfile::tempdir().unwrap();
        let kept = KeptNotes::new(temp.path());
        kept.add("Tear the build box down.", Audience::Lead)
            .unwrap();
        kept.add("Use --locked.", Audience::AllWorkers).unwrap();
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        let (window, _) = info_with_notes(cx, temp.path(), kept.list(), Some(session.clone()));
        act(cx, window, |window, cx| {
            window.click(("remove-note", 1usize), cx)
        });
        cx.run_until_parked();
        assert_eq!(sent(&session, cx), ["/notes remove 1"]);
        // The file is the session's to change.
        assert_eq!(kept.list().unwrap().len(), 2);
        act(cx, window, |window, _| {
            assert!(window.try_find(("kept-note", 1usize)).is_none());
            assert!(window.try_find(("kept-note", 2usize)).is_some());
        });
    }

    #[gpui_kit::test]
    fn optimistic_controls_belong_to_the_shown_session(cx: &mut TestAppContext) {
        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let a = cx.new(|cx| LiveSession::for_tests("a", cx));
        let b = cx.new(|cx| LiveSession::for_tests("b", cx));
        for session in [&a, &b] {
            session.update(cx, |session, cx| {
                session.set_status(
                    Reading {
                        settings: LiveSettings {
                            outside: true,
                            ..LiveSettings::default()
                        },
                        ..Reading::default()
                    },
                    Activity::default(),
                    cx,
                )
            });
        }
        let title = cx.read(|cx| workspace.read(cx).title_bar().clone());
        act(cx, window, |window, cx| {
            title.update(cx, |title, cx| {
                title.set_live_session(Some(a.clone()), window, cx);
                title.toggle_info(cx);
            })
        });
        act(cx, window, |window, cx| window.click("outside-access", cx));
        act(cx, window, |window, cx| window.click("both", cx));
        act(cx, window, |window, cx| {
            title.update(cx, |title, cx| {
                title.set_live_session(Some(b.clone()), window, cx);
                if !title.is_info_open() {
                    title.toggle_info(cx);
                }
            })
        });
        act(cx, window, |window, _| {
            assert_eq!(window.find("outside-access").checked(), Some(true));
            assert_eq!(window.find("one").checked(), Some(true));
            assert_eq!(window.find("both").checked(), Some(false));
        });
        assert!(cx.read(|cx| b.read(cx).queued().is_empty()));
    }

    use super::Field;
    use crate::live::LiveSession;
    use crate::tests::{act, open, row_of};
    use crate::{Startup, menus};
    use arko::remote::{Activity, LiveSettings, Models, Reading};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
    use std::sync::Arc;
    use std::time::SystemTime;

    fn start(cx: &mut TestAppContext) {
        let backend = Arc::new(crate::backend::FakeBackend::sample(
            "/arko",
            SystemTime::now(),
        ));
        cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    }

    fn shows(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) -> bool {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    /// The title of an open session opens its info, and Session › Info
    /// opens and closes it too.
    #[gpui_kit::test]
    fn the_title_and_the_menu_open_the_session_info(cx: &mut TestAppContext) {
        start(cx);
        let (window, workspace) = open(cx, 1300.);
        assert!(!shows(window, cx, "session-title-button"), "no session yet");
        let row = row_of(&workspace, "Split the engine out of main.rs", cx);
        act(cx, window, |window, cx| window.click(("row", row), cx));
        act(cx, window, |window, cx| {
            window.click("session-title-button", cx)
        });
        assert!(shows(window, cx, "session-info"));
        act(cx, window, |window, cx| {
            window.dispatch_action(Box::new(menus::SessionInfo), cx)
        });
        assert!(!shows(window, cx, "session-info"));
        act(cx, window, |window, cx| {
            window.dispatch_action(Box::new(menus::SessionInfo), cx)
        });
        assert!(shows(window, cx, "session-info"));
    }

    /// Stack labels above their values to fit even the narrowest window.
    #[gpui_kit::test]
    fn the_info_fits_a_narrow_window(cx: &mut TestAppContext) {
        start(cx);
        let (window, workspace) = open(cx, 400.);
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        cx.update_window(window, |_, window, cx| {
            title_bar.update(cx, |bar, cx| {
                bar.set_live_session(Some(session.clone()), window, cx);
                bar.toggle_info(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let (bounds, viewport) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                (
                    window.try_find("session-info").map(|found| found.bounds()),
                    window.viewport_size(),
                )
            })
            .unwrap();
        let bounds = bounds.expect("the info shows");
        assert!(
            bounds.origin.x >= gpui_kit::px(0.)
                && bounds.origin.x + bounds.size.width <= viewport.width,
            "{bounds:?} in {viewport:?}"
        );
    }

    /// The command lines the session was sent.
    fn sent(session: &Entity<LiveSession>, cx: &mut TestAppContext) -> Vec<String> {
        cx.read(|cx| {
            session
                .read(cx)
                .queued()
                .iter()
                .filter_map(|input| match input {
                    arko::Input::Message(message) => Some(message.text.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    /// A switch shows a click at once, before the session's status says
    /// so, and for a while after if it never does. A click on the segment
    /// chosen already sends nothing.
    #[gpui_kit::test]
    fn a_click_shows_at_once(cx: &mut TestAppContext) {
        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        let reading = Reading {
            models: Models {
                has_workers: true,
                ..Models::default()
            },
            ..Reading::default()
        };
        session.update(cx, |session, cx| {
            session.set_status(reading, Activity::default(), cx)
        });
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        cx.update_window(window, |_, window, cx| {
            title_bar.update(cx, |bar, cx| {
                bar.set_live_session(Some(session.clone()), window, cx);
                bar.toggle_info(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let checked = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find("outside-access")
                    .and_then(|found| found.checked())
            })
            .unwrap()
        };
        assert_eq!(checked(cx), Some(false));
        // A screen reader names the switch as its row does.
        let label = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find("outside-access")
                    .and_then(|found| found.label().map(str::to_string))
            })
            .unwrap();
        assert_eq!(label.as_deref(), Some("Outside access"));
        act(cx, window, |window, cx| window.click("outside-access", cx));
        assert_eq!(checked(cx), Some(true));
        // Clicking again before the status update switches it back off.
        act(cx, window, |window, cx| window.click("outside-access", cx));
        assert_eq!(checked(cx), Some(false));
        act(cx, window, |window, cx| window.click("outside-access", cx));
        // One is already selected.
        act(cx, window, |window, cx| window.click("one", cx));
        assert_eq!(
            sent(&session, cx),
            ["/outside on", "/outside off", "/outside on"]
        );
        // The session never confirmed the change. Restore the reported
        // status.
        cx.executor().advance_clock(super::HOLD);
        cx.run_until_parked();
        assert_eq!(checked(cx), Some(false));
    }

    /// Opens Session info before or after the conversation starts
    /// (`started`). Hovers over `id` and returns whether a tooltip
    /// appeared.
    fn tooltip_on(cx: &mut TestAppContext, started: bool, id: &'static str) -> bool {
        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let reading = Reading {
            models: Models {
                started,
                ..Models::default()
            },
            ..Reading::default()
        };
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        session.update(cx, |session, cx| {
            session.set_status(reading, Activity::default(), cx)
        });
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        cx.update_window(window, |_, window, cx| {
            title_bar.update(cx, |bar, cx| {
                bar.set_live_session(Some(session.clone()), window, cx);
                bar.toggle_info(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        // The rows are past the first screenful of the info.
        for _ in 0..40 {
            let seen = cx
                .update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    let info = window.find("session-info").bounds();
                    window
                        .try_find(id)
                        .is_some_and(|found| info.contains(&found.bounds().center()))
                })
                .unwrap();
            if seen {
                break;
            }
            act(cx, window, |window, cx| {
                window.scroll(
                    "session-info",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(-120.),
                    )),
                    cx,
                )
            });
        }
        let center = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let bounds = window.find(id).bounds();
                gpui_kit::point(bounds.origin.x + gpui_kit::px(10.), bounds.center().y)
            })
            .unwrap();
        let cx = &mut gpui_kit::VisualTestContext::from_window(window, cx);
        cx.simulate_mouse_move(center, None, gpui_kit::Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.debug_bounds("tooltip").is_some()
    }

    /// Once a conversation starts, show tooltips for settings the user
    /// can no longer change. Hide them until then.
    #[gpui_kit::test]
    fn the_settings_a_conversation_fixes_say_so_on_hover(cx: &mut TestAppContext) {
        assert!(tooltip_on(cx, true, "text-replies"));
    }

    #[gpui_kit::test]
    fn the_settings_a_conversation_fixes_say_nothing_before_it_starts(cx: &mut TestAppContext) {
        assert!(!tooltip_on(cx, false, "text-replies"));
    }

    /// Use terminal commands for model selection, worker billing, daily
    /// API budget, nesting depth, retry cap, and message copies. Show
    /// each choice immediately. Hide these controls in sessions without
    /// workers.
    #[gpui_kit::test]
    fn the_worker_settings_send_the_terminals_commands(cx: &mut TestAppContext) {
        use arko::{ModelChoice, WorkerBilling, workers};

        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let reading = |has_workers| Reading {
            settings: LiveSettings {
                worker_models: ModelChoice::Agent,
                worker_billing: WorkerBilling::Ask,
                api_budget: None,
                worker_depth: 2,
                worker_retry_cap: Some(5),
                message_copies: true,
                ..LiveSettings::default()
            },
            models: Models {
                started: true,
                has_workers,
                ..Models::default()
            },
            ..Reading::default()
        };
        let alone = cx.new(|cx| LiveSession::for_tests("alone", cx));
        alone.update(cx, |session, cx| {
            session.set_status(reading(false), Activity::default(), cx)
        });
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        session.update(cx, |session, cx| {
            session.set_status(reading(true), Activity::default(), cx)
        });
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        let show = |cx: &mut TestAppContext, shown: &Entity<LiveSession>| {
            cx.update_window(window, |_, window, cx| {
                title_bar.update(cx, |bar, cx| {
                    bar.set_live_session(Some(shown.clone()), window, cx);
                    if !bar.is_info_open() {
                        bar.toggle_info(cx);
                    }
                })
            })
            .unwrap();
            cx.run_until_parked();
        };
        show(cx, &alone);
        assert!(!shows(window, cx, "worker-models"));
        assert!(!shows(window, cx, "worker-billing"));
        assert!(!shows(window, cx, "api-budget"));
        assert!(!shows(window, cx, "worker-depth"));
        assert!(!shows(window, cx, "message-copies"));
        assert!(!shows(window, cx, "worker-retry-cap"));
        show(cx, &session);
        // The rows start below the fold and span more than one screen.
        // Scroll each into view before clicking.
        let click = |cx: &mut TestAppContext, id: &'static str| {
            for _ in 0..40 {
                let toward = cx
                    .update_window(window, |_, window, cx| {
                        window.render_frame(cx);
                        let info = window.find("session-info").bounds();
                        let found = window.find(id).bounds();
                        if found.top() < info.top() {
                            120.
                        } else if found.bottom() > info.bottom() {
                            -120.
                        } else {
                            0.
                        }
                    })
                    .unwrap();
                if toward == 0. {
                    break;
                }
                act(cx, window, |window, cx| {
                    window.scroll(
                        "session-info",
                        gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                            gpui_kit::px(0.),
                            gpui_kit::px(toward),
                        )),
                        cx,
                    )
                });
            }
            act(cx, window, |window, cx| window.click(id, cx));
        };
        let checked = |cx: &mut TestAppContext, id: &'static str| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id).and_then(|found| found.checked())
            })
            .unwrap()
        };
        assert_eq!(checked(cx, "worker-models-agent"), Some(true));
        assert_eq!(checked(cx, "worker-models-profiles"), Some(false));
        assert_eq!(checked(cx, "worker-billing-ask"), Some(true));
        assert_eq!(checked(cx, "worker-billing-plans"), Some(false));
        assert_eq!(checked(cx, "api-budget"), Some(false));
        assert_eq!(checked(cx, "worker-depth-2"), Some(true));
        assert_eq!(checked(cx, "message-copies"), Some(true));
        assert_eq!(checked(cx, "worker-retry-cap"), Some(true));
        click(cx, "worker-models-profiles");
        click(cx, "worker-billing-plans");
        click(cx, "api-budget");
        click(cx, "worker-depth-3");
        // The choice shows at once, and the one chosen already sends nothing.
        assert_eq!(checked(cx, "worker-models-profiles"), Some(true));
        assert_eq!(checked(cx, "worker-models-agent"), Some(false));
        assert_eq!(checked(cx, "worker-billing-plans"), Some(true));
        assert_eq!(checked(cx, "worker-billing-ask"), Some(false));
        assert_eq!(checked(cx, "api-budget"), Some(true));
        assert_eq!(checked(cx, "worker-depth-3"), Some(true));
        click(cx, "worker-billing-plans");
        click(cx, "worker-depth-3");
        click(cx, "worker-depth-1");
        // Message copies are a switch.
        click(cx, "message-copies");
        assert_eq!(checked(cx, "message-copies"), Some(false));
        // The retry cap switch affects running workers immediately.
        click(cx, "worker-retry-cap");
        assert_eq!(checked(cx, "worker-retry-cap"), Some(false));
        assert_eq!(
            sent(&session, cx),
            [
                "/worker-models profiles",
                "/worker-billing plans",
                "/api-budget on",
                workers::depth_command(3).as_str(),
                "/worker-depth 1",
                workers::copies_command(false).as_str(),
                "/worker-retry-cap off",
            ]
        );
        for command in sent(&session, cx) {
            assert!(arko::commands::find(&command).is_some(), "{command}");
        }
        // The session's own status shows once it comes.
        session.update(cx, |session, cx| {
            let mut next = reading(true);
            next.settings.worker_models = ModelChoice::Session;
            next.settings.worker_billing = WorkerBilling::Api;
            next.settings.api_budget = Some(20.0);
            next.settings.worker_depth = 4;
            next.settings.message_copies = false;
            next.settings.worker_retry_cap = None;
            session.set_status(next, Activity::default(), cx)
        });
        cx.executor().advance_clock(super::HOLD);
        cx.run_until_parked();
        assert_eq!(checked(cx, "worker-models-session"), Some(true));
        assert_eq!(checked(cx, "worker-billing-api"), Some(true));
        assert_eq!(checked(cx, "api-budget"), Some(true));
        assert_eq!(checked(cx, "worker-depth-4"), Some(true));
        assert_eq!(checked(cx, "message-copies"), Some(false));
        assert_eq!(checked(cx, "worker-retry-cap"), Some(false));
    }

    /// Scrolls `id` into view in Session info and clicks it.
    fn click_in_info(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
        for _ in 0..40 {
            let toward = cx
                .update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    let info = window.find("session-info").bounds();
                    let found = window.find(id).bounds();
                    if found.top() < info.top() {
                        120.
                    } else if found.bottom() > info.bottom() {
                        -120.
                    } else {
                        0.
                    }
                })
                .unwrap();
            if toward == 0. {
                break;
            }
            act(cx, window, |window, cx| {
                window.scroll(
                    "session-info",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(toward),
                    )),
                    cx,
                )
            });
        }
        act(cx, window, |window, cx| window.click(id, cx));
    }

    /// Send `/tools` and show the choice from session status even if it
    /// takes effect only on the next message. Ignore clicks during a
    /// turn. Hide this setting in Chat and in builds without code mode.
    #[gpui_kit::test]
    fn the_tools_send_the_terminals_command(cx: &mut TestAppContext) {
        use arko::code_mode::Tools;
        use arko::remote::ToolsStatus;

        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let reading = |tools: Option<ToolsStatus>| Reading {
            settings: LiveSettings {
                tools,
                ..LiveSettings::default()
            },
            models: Models {
                started: true,
                ..Models::default()
            },
            ..Reading::default()
        };
        let classic = ToolsStatus {
            session: Tools::Classic,
            current: Some(Tools::Classic),
            about: "Calls tools one at a time. A change rereads the conversation without the prompt cache.".into(),
            ..ToolsStatus::default()
        };
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        session.update(cx, |session, cx| {
            session.set_status(reading(None), Activity::default(), cx)
        });
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        cx.update_window(window, |_, window, cx| {
            title_bar.update(cx, |bar, cx| {
                bar.set_live_session(Some(session.clone()), window, cx);
                bar.toggle_info(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert!(shows(window, cx, "session-info"));
        assert!(!shows(window, cx, "tools-classic"));
        assert!(!shows(window, cx, "tools-about"));
        session.update(cx, |session, cx| {
            session.set_status(reading(Some(classic.clone())), Activity::default(), cx)
        });
        cx.run_until_parked();
        let checked = |cx: &mut TestAppContext, id: &'static str| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id).and_then(|found| found.checked())
            })
            .unwrap()
        };
        assert_eq!(checked(cx, "tools-classic"), Some(true));
        assert_eq!(checked(cx, "tools-both"), Some(false));
        assert!(shows(window, cx, "tools-about"));
        // Once the conversation has started, a project instructions change
        // waits for the next one.
        assert!(shows(window, cx, "project-instructions-about"));
        // A click sends /tools, and the choice shows once the session's
        // status says it, with the words that go with it.
        click_in_info(window, cx, "tools-code");
        assert_eq!(sent(&session, cx), ["/tools code"]);
        assert_eq!(checked(cx, "tools-classic"), Some(true));
        let switching = ToolsStatus {
            pending: Some(Tools::Code),
            session: Tools::Code,
            about: "Uses run_code for files, the shell and search. Currently classic. The next message reads the whole conversation again without the prompt cache.".into(),
            ..classic.clone()
        };
        session.update(cx, |session, cx| {
            session.set_status(reading(Some(switching.clone())), Activity::default(), cx)
        });
        cx.run_until_parked();
        assert_eq!(checked(cx, "tools-code"), Some(true));
        assert_eq!(checked(cx, "tools-classic"), Some(false));
        // The one chosen sends nothing.
        click_in_info(window, cx, "tools-code");
        assert_eq!(sent(&session, cx), ["/tools code"]);
        // Follow changes from the composer too, including a switch back to
        // classic tools with `/tools`.
        click_in_info(window, cx, "tools-both");
        session.update(cx, |session, cx| {
            session.set_status(reading(Some(classic.clone())), Activity::default(), cx)
        });
        cx.run_until_parked();
        assert_eq!(checked(cx, "tools-classic"), Some(true));
        assert_eq!(checked(cx, "tools-both"), Some(false));
        assert_eq!(sent(&session, cx), ["/tools code", "/tools both"]);
        for command in sent(&session, cx) {
            assert!(arko::commands::find(&command).is_some(), "{command}");
        }
        // While a turn works, Arko would refuse a change, so the choices
        // take no click.
        let working = Activity {
            working: true,
            ..Activity::default()
        };
        session.update(cx, |session, cx| {
            session.set_status(reading(Some(switching.clone())), working, cx)
        });
        cx.run_until_parked();
        click_in_info(window, cx, "tools-both");
        assert_eq!(checked(cx, "tools-code"), Some(true));
        assert_eq!(sent(&session, cx), ["/tools code", "/tools both"]);
    }

    /// When Arko can increase the main agent's context window, replace
    /// the size beside the main agent's handover setting with a menu.
    /// Offer Arko's sizes and send `/context-window` even during a turn.
    /// Show the new value only after session status confirms it. Hide the
    /// menu for other models or logins.
    #[gpui_kit::test]
    fn the_context_window_sends_the_terminals_command(cx: &mut TestAppContext) {
        use arko::remote::WindowSetting;

        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let astra = |tokens| WindowSetting {
            model: "gpt-6.2-astra".into(),
            tokens,
            default: 272_000,
            max: 872_000,
        };
        let reading = |chatgpt_window: Option<WindowSetting>| Reading {
            context_window: Some(
                chatgpt_window
                    .as_ref()
                    .map_or(272_000, |shown| shown.tokens),
            ),
            settings: LiveSettings {
                chatgpt_window,
                handover_at: 222_800,
                ..LiveSettings::default()
            },
            models: Models {
                started: true,
                ..Models::default()
            },
            ..Reading::default()
        };
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        let status = |cx: &mut TestAppContext, setting, activity| {
            session.update(cx, |session, cx| {
                session.set_status(reading(setting), activity, cx)
            });
            cx.run_until_parked();
        };
        status(cx, None, Activity::default());
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        cx.update_window(window, |_, window, cx| {
            title_bar.update(cx, |bar, cx| {
                bar.set_live_session(Some(session.clone()), window, cx);
                bar.toggle_info(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert!(shows(window, cx, "session-info"));
        assert!(!shows(window, cx, "context-window"));
        assert!(!shows(window, cx, "context-window-about"));
        assert!(shows(window, cx, "main-of-window"));

        status(cx, Some(astra(272_000)), Activity::default());
        let shown = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find("context-window")
                    .and_then(|found| found.label().map(str::to_string))
            })
            .unwrap()
        };
        assert_eq!(shown(cx).as_deref(), Some("Context window, 272k"));
        assert!(shows(window, cx, "context-window-about"));
        assert!(
            !shows(window, cx, "main-of-window"),
            "the row below says it"
        );
        // Offer the same sizes as Arko in the same order.
        let choose = |cx: &mut TestAppContext, item: usize| {
            act(cx, window, |window, cx| window.click("context-window", cx));
            act(cx, window, |window, cx| {
                window.within("popup-menu").click(item, cx)
            });
        };
        choose(cx, 7);
        assert_eq!(sent(&session, cx), ["/context-window gpt-6.2-astra max"]);
        assert!(shows(window, cx, "session-info"), "the info stays open");
        // Only the status moves the size.
        assert_eq!(shown(cx).as_deref(), Some("Context window, 272k"));
        status(cx, Some(astra(872_000)), Activity::default());
        assert_eq!(shown(cx).as_deref(), Some("Context window, 872k"));
        // The size it has sends nothing.
        choose(cx, 7);
        assert_eq!(sent(&session, cx).len(), 1);
        // Arko takes a change while a turn works.
        let working = Activity {
            working: true,
            ..Activity::default()
        };
        status(cx, Some(astra(872_000)), working);
        choose(cx, 3);
        choose(cx, 0);
        assert_eq!(
            sent(&session, cx),
            [
                "/context-window gpt-6.2-astra max",
                "/context-window gpt-6.2-astra 500k",
                "/context-window gpt-6.2-astra default",
            ]
        );
    }

    /// A menu of sizes open when the status says a new window, of another
    /// model or another size, closes, and a choice from it made as the
    /// status changed sends nothing. The window is the model's in every
    /// session, so a size for the model before would change the wrong one.
    #[gpui_kit::test]
    fn a_menu_of_sizes_follows_the_status(cx: &mut TestAppContext) {
        use arko::remote::WindowSetting;

        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let setting = |model: &str, tokens| WindowSetting {
            model: model.into(),
            tokens,
            default: 272_000,
            max: 872_000,
        };
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        let status = |cx: &mut TestAppContext, setting: WindowSetting| {
            let reading = Reading {
                settings: LiveSettings {
                    chatgpt_window: Some(setting),
                    ..LiveSettings::default()
                },
                ..Reading::default()
            };
            session.update(cx, |session, cx| {
                session.set_status(reading, Activity::default(), cx)
            });
            cx.run_until_parked();
        };
        status(cx, setting("gpt-6.2-astra", 272_000));
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        cx.update_window(window, |_, window, cx| {
            title_bar.update(cx, |bar, cx| {
                bar.set_live_session(Some(session.clone()), window, cx);
                bar.toggle_info(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let menu_open = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("popup-menu").is_some()
            })
            .unwrap()
        };
        let open_menu = |cx: &mut TestAppContext| {
            act(cx, window, |window, cx| window.click("context-window", cx));
            assert!(menu_open(cx));
        };
        // Another model.
        open_menu(cx);
        status(cx, setting("gpt-6-luna", 272_000));
        assert!(!menu_open(cx));
        // Another size, set from the composer, say.
        open_menu(cx);
        status(cx, setting("gpt-6-luna", 500_000));
        assert!(!menu_open(cx));
        assert!(shows(window, cx, "session-info"));
        // A choice the status no longer offers sends nothing.
        let info = cx.read(|cx| title_bar.read(cx).info().clone());
        cx.update_window(window, |_, window, cx| {
            info.update(cx, |info, cx| {
                info.choose_window("gpt-6.2-astra", 872_000, window, cx);
                info.choose_window("gpt-6-luna", 500_000, window, cx);
                info.choose_window("gpt-6-luna", 450_000, window, cx);
            })
        })
        .unwrap();
        assert!(sent(&session, cx).is_empty());
        cx.update_window(window, |_, window, cx| {
            info.update(cx, |info, cx| {
                info.choose_window("gpt-6-luna", 872_000, window, cx)
            })
        })
        .unwrap();
        assert_eq!(sent(&session, cx), ["/context-window gpt-6-luna max"]);
    }

    /// Show the cache timer's keep-warm choices in Session info and send
    /// the terminal commands. In Chat, keep this visible just after
    /// context when the panel opens.
    #[gpui_kit::test]
    fn keep_warm_shows_and_starts_from_the_info(cx: &mut TestAppContext) {
        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let session = cx.new(|cx| {
            let mut session = LiveSession::for_tests("s1", cx);
            session.set_mode(crate::backend::Mode::Chat);
            session
        });
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        cx.update_window(window, |_, window, cx| {
            title_bar.update(cx, |bar, cx| {
                bar.set_live_session(Some(session.clone()), window, cx);
                bar.toggle_info(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert!(shows(window, cx, "keep-warm"));
        assert!(shows(window, cx, "Keep warm for 1 hour"));
        assert!(!shows(window, cx, "Stop"));
        act(cx, window, |window, cx| {
            window.click("Keep warm for 8 hours", cx)
        });
        assert_eq!(sent(&session, cx), ["/keep-warm 8h"]);
    }

    /// Use terminal commands for live settings. Settings locked when the
    /// conversation started stay fixed.
    #[gpui_kit::test]
    fn live_settings_send_the_terminals_commands(cx: &mut TestAppContext) {
        start(cx);
        let (window, workspace) = open(cx, 1300.);
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        let reading = Reading {
            settings: LiveSettings {
                handover_at: 950_000,
                workers_handover_at: 200_000,
                background_after: 600,
                ..LiveSettings::default()
            },
            models: Models {
                started: true,
                has_workers: true,
                ..Models::default()
            },
            ..Reading::default()
        };
        session.update(cx, |session, cx| {
            session.set_status(reading, Activity::default(), cx)
        });
        let title_bar = cx.read(|cx| workspace.read(cx).title_bar().clone());
        cx.update_window(window, |_, window, cx| {
            title_bar.update(cx, |bar, cx| {
                bar.set_live_session(Some(session.clone()), window, cx);
                bar.toggle_info(cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert!(shows(window, cx, "session-info"));
        let info = cx.read(|cx| title_bar.read(cx).info().clone());
        // The fields show the settings.
        let main = cx.read(|cx| info.read(cx).field(Field::HandoverMain));
        assert_eq!(cx.read(|cx| main.read(cx).value().to_string()), "950k");
        let after = cx.read(|cx| info.read(cx).field(Field::BackgroundAfter));
        assert_eq!(cx.read(|cx| after.read(cx).value().to_string()), "10m");
        let wakes = cx.read(|cx| info.read(cx).field(Field::MonitorWakes));
        assert_eq!(cx.read(|cx| wakes.read(cx).value().to_string()), "auto");

        act(cx, window, |window, cx| window.click("outside-access", cx));
        // Clicking a fixed setting changes nothing.
        act(cx, window, |window, cx| window.click("text-replies", cx));
        act(cx, window, |window, cx| {
            main.update(cx, |input, cx| {
                input.set_value("300k", window, cx);
                input.focus(window, cx);
            });
        });
        act(cx, window, |window, cx| window.press("enter", cx));
        assert_eq!(
            sent(&session, cx),
            ["/outside on", "/handover-at main 300k"]
        );
        // Enter on the size set already sends nothing. A size the session
        // would refuse says why under the field, and sends nothing either.
        for typed in ["950k", "300"] {
            act(cx, window, |window, cx| {
                main.update(cx, |input, cx| {
                    input.set_value(typed, window, cx);
                    input.focus(window, cx);
                })
            });
            act(cx, window, |window, cx| window.press("enter", cx));
        }
        assert_eq!(
            sent(&session, cx),
            ["/outside on", "/handover-at main 300k"]
        );
        assert!(
            cx.read(|cx| info.read(cx).error(Field::HandoverMain).is_some()),
            "no reason under the field"
        );
        assert!(shows(window, cx, "session-info"), "Enter closed the info");
        // Monitor wakes sends /monitor-wakes, and says why it can't take a
        // time longer than a day.
        for typed in ["always", "25h"] {
            act(cx, window, |window, cx| {
                wakes.update(cx, |input, cx| {
                    input.set_value(typed, window, cx);
                    input.focus(window, cx);
                })
            });
            act(cx, window, |window, cx| window.press("enter", cx));
        }
        assert_eq!(
            sent(&session, cx),
            [
                "/outside on",
                "/handover-at main 300k",
                "/monitor-wakes always"
            ]
        );
        assert!(cx.read(|cx| info.read(cx).error(Field::MonitorWakes).is_some()));
    }
}
