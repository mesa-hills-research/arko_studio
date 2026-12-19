//! The main column shows the transcript's reading column with a composer
//! below it. It can show the window's current session or a new session
//! waiting for its first message.
//!
//! The composer has its own view so typing redraws only the composer. The
//! session view distinguishes the first message of a new session from an
//! ordinary message, a note during a turn, an answer to the agent, or a
//! command handled by the app.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::tooltip::{ManagedTooltipExt as _, Tooltip};
use gpui_kit::component::{
    ActiveTheme as _, ControlStyle, Disableable as _, Icon, IconName, Selectable as _,
    Sizable as _, ThemeStyled as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    concentric_radius, h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::approvals::{ApprovalTray, TrayEvent, TraySelection};
use crate::backend::{Mode, ModelChoices, NewSession, SessionEntry, SharedBackend};
use crate::composer::{Attached, Composer, ComposerEvent, Outgoing};
use crate::editing::{self, Change, Choice};
use crate::layout::WidthClass;
use crate::live::{LiveSession, LiveSessions, Phase, PromptKind, Sent};
use crate::loaded::Loaded;
use crate::questions::{AnswerPanel, AnswerPanelEvent};
use crate::transcript::{AgentFilter, FindStatus, TranscriptEvent, TranscriptView};
use crate::workers::Usual;
use crate::{drafts, menus, prefs, segmented};

/// How many recent folders Change… offers.
const RECENT_FOLDERS: usize = 8;

/// How long typing rests before the draft is kept.
const DRAFT_REST: std::time::Duration = std::time::Duration::from_millis(300);
/// The interval after a keystroke that still counts as typing. New
/// questions wait in a chip during this interval instead of opening the
/// answer panel.
const TYPING_REST: std::time::Duration = std::time::Duration::from_secs(2);

/// The mode, folder, and model for a new session before its first message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub mode: Mode,
    /// The folder selected with Change…. `None` uses the most recent
    /// folder.
    pub folder: Option<PathBuf>,
    /// The model chosen in the chip's popover. `None` uses the default.
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// An action the main column asks the window to perform.
#[derive(Debug, Clone)]
pub enum SessionViewEvent {
    /// A new session started with its first message. The window shows it.
    Created(Entity<LiveSession>),
    /// Open Settings › Models & accounts, on the row with this ID if one is
    /// given (`openrouter-settings`).
    OpenAccounts(Option<&'static str>),
    /// Show the session's waiting prompt again.
    ShowPrompt,
    /// The reader opened a worker's card in the transcript.
    OpenWorker(SharedString),
    /// A message went to the worker named here. It shows in that worker's
    /// transcript only.
    SentToWorker(SharedString),
    /// A new branch for the window to open.
    OpenBranch(Box<Branched>),
}

/// A new session branch to open.
#[derive(Debug, Clone)]
pub struct Branched {
    /// The entry shown until the next session list refresh.
    pub entry: SessionEntry,
    /// The first message to send when the branch opens.
    pub first: Option<arko::Message>,
    /// The draft to show in the composer.
    pub draft: Option<String>,
}

/// The find bar at the top of the transcript (Mod+F).
struct FindBar {
    input: Entity<InputState>,
    /// The previous keyboard focus to restore when the bar closes.
    before: Option<FocusHandle>,
    status: FindStatus,
    _input: Subscription,
}

/// The key context of the find bar.
pub const FIND_CONTEXT: &str = "FindBar";

/// The key context for choosing Chat or Agent and a model in the chip's
/// popover.
const MODE_CHOICE_CONTEXT: &str = "ModeChoice";

/// Binds Enter and Space to activate the focused button in the chip's
/// popover. GPUI Kit normally closes the popover on either key without
/// selecting an item.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", NoAction, Some(MODE_CHOICE_CONTEXT)),
        KeyBinding::new("space", NoAction, Some(MODE_CHOICE_CONTEXT)),
    ]);
}

/// A message of the user's being edited in the composer.
struct Editing {
    /// The message, by its item.
    item: u64,
    /// What the composer held before, given back when the edit ends.
    draft: String,
    images: Vec<Attached>,
    /// Counts images no longer stored by the session. The edit proceeds
    /// without them.
    lost_images: usize,
}

/// Reports missing images for an edit or resend ("1 image is no longer
/// kept").
fn images_not_kept(count: usize) -> Option<String> {
    (count > 0).then(|| {
        format!(
            "{} no longer kept",
            crate::figures::plural(count, "image is", "images are")
        )
    })
}

/// The number of recent transcripts cached by the window. Switching back
/// restores a cached transcript immediately at its previous position.
const KEPT_TRANSCRIPTS: usize = 4;

/// A session's answer panel, with what is filled in.
struct KeptPanel {
    session: WeakEntity<LiveSession>,
    view: Entity<AnswerPanel>,
    _events: Subscription,
}

/// A session's approval tray, with what is checked.
struct KeptTray {
    session: WeakEntity<LiveSession>,
    view: Entity<ApprovalTray>,
    _events: Subscription,
}

/// A session's transcript, for the opening of its feed it shows.
struct KeptTranscript {
    session: EntityId,
    opening: u64,
    view: Entity<TranscriptView>,
    _events: Subscription,
}

impl EventEmitter<SessionViewEvent> for SessionView {}

/// The main column for an open session or a new session that hasn't
/// started yet.
pub struct SessionView {
    /// How many times it has drawn (for tests and measurements).
    renders: usize,
    session: Option<Entity<LiveSession>>,
    draft: Draft,
    /// Folders of recent agent sessions in reverse chronological order.
    recent_folders: Vec<PathBuf>,
    /// The user's home folder. New sessions use it as a last resort.
    home: Option<PathBuf>,
    /// The models a new session can start on, by the folder they were
    /// listed for (none for a chat).
    models: Loaded<Option<PathBuf>, ModelChoices>,
    /// The model and effort from Settings for new sessions at the last
    /// render.
    defaults_shown: (Option<String>, Option<String>),
    composer: Entity<Composer>,
    composer_empty: bool,
    width: WidthClass,
    /// The status bar's Web page popover shows, with the device that waits
    /// in it, so the card above the message box gives way.
    web_page_open: bool,
    /// Answer panels for sessions with open questions. Each panel keeps
    /// partially entered answers when the window switches sessions.
    panels: Vec<KeptPanel>,
    /// Approval trays retained for the lifetime of each session. Checked
    /// requests stay checked when the user switches sessions. Include
    /// message tracks the composer even without a pending request.
    trays: Vec<KeptTray>,
    /// Whether the answer panel shows.
    panel_open: bool,
    /// Whether the window shows the session view rather than Settings.
    presented: bool,
    /// The focus to restore when the panel closes after Alt+Q.
    panel_return: Option<FocusHandle>,
    /// When the user last changed the composer's text.
    last_key: Option<std::time::Instant>,
    /// The least and the most lines the composer shows ([`Self::sync_expanded`]).
    composer_rows: (usize, usize),
    /// The worker the composer writes to (`/message r1 …`), chosen in the
    /// workers panel.
    target: Option<SharedString>,
    /// The message the composer edits.
    editing: Option<Editing>,
    /// The key and contents of the last draft this window loaded or saved,
    /// including any text returned since then. Excludes edits from other
    /// windows unless this window received them.
    synced: Option<(String, Outgoing)>,
    /// Text restored during a recording. It belongs to the draft until
    /// the composer can accept it at the end of the recording.
    held: Option<Outgoing>,
    find: Option<FindBar>,
    model_filter: Entity<InputState>,
    /// The Chat | Agent switch in a new session's empty transcript, and the
    /// one in the chip's popover.
    mode_focus: FocusHandle,
    mode_menu_focus: FocusHandle,
    /// Main agent | New workers in the chip's popover.
    model_for_focus: FocusHandle,
    _session: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
    _draft: Option<Task<()>>,
    /// Recently displayed transcripts with the newest last.
    transcripts: Vec<KeptTranscript>,
    /// Whether the window has closed. A closed window displays nothing
    /// and stops saving drafts.
    closed: bool,
    /// What the model list knows of OpenRouter.
    openrouter: OpenRouterSeen,
    /// The read of what the model list knows of OpenRouter, while it runs.
    reading_openrouter: Option<Task<()>>,
    /// The last effort Arko recorded for each model. After a session
    /// runs, opening the model list refreshes the stored effort.
    last_efforts: std::collections::HashMap<String, Loaded<(), Option<String>>>,
    /// Models available for switching in the open session based on its
    /// status at lookup time. Listing them may run `claude`, so it runs
    /// off the UI thread.
    session_models: Loaded<arko::remote::Models, ModelChoices>,
    /// Whether the list shows models for new workers instead of the main
    /// agent after the conversation starts.
    lists_worker_models: bool,
}

/// The submitted composer contents and recipient to restore if Arko
/// refuses the send.
struct Unsent {
    /// The text it took, all the composer held.
    text: String,
    images: Vec<Attached>,
    /// The worker the composer wrote to, or none when it wrote to Arko.
    target: Option<SharedString>,
    /// It went to `target` as a message (a command typed in the worker's
    /// view goes to Arko).
    to_worker: bool,
    /// The questions it answered.
    answers: Vec<String>,
    /// The composer contents immediately after sending. Restore a draft
    /// in place only if these contents haven't changed, to avoid
    /// replacing later edits.
    left: Left,
    /// The Include message setting to restore with the submitted text.
    message: Option<arko::approvals::MessageSwitch>,
}

/// The text left in the composer and the identities of the remaining
/// images.
struct Left {
    text: String,
    images: Vec<Attached>,
}

impl Left {
    fn of(composer: &Composer, cx: &App) -> Self {
        Self {
            text: composer.expanded_text(cx),
            images: composer.images().to_vec(),
        }
    }

    /// Whether `composer` holds just this.
    fn holds(&self, composer: &Composer, cx: &App) -> bool {
        let images = composer.images();
        composer.expanded_text(cx) == self.text
            && images.len() == self.images.len()
            && images.iter().zip(&self.images).all(|(a, b)| a.is(b))
    }
}

/// Window state to restore if Arko refuses a send.
enum Given {
    /// What the composer held.
    Message(Unsent),
    /// What the answer panel held.
    Answers(arko::questions::Answers),
    /// Which requests in the approval tray were checked and which took
    /// their option, and the words the composer gave the answer.
    Approvals {
        selection: TraySelection,
        words: Option<Unsent>,
    },
    Nothing,
}

impl Given {
    /// The message it took from the composer, if any.
    fn into_message(self) -> Option<Unsent> {
        match self {
            Given::Message(unsent)
            | Given::Approvals {
                words: Some(unsent),
                ..
            } => Some(unsent),
            _ => None,
        }
    }
}

/// The view waiting for a send result, the destination session, and the
/// opening attempt that accepted the send. The result and any resulting
/// prompt apply only while the view shows that attempt of that session.
#[derive(Clone)]
struct Owner {
    session: Entity<LiveSession>,
    attempt: u64,
}

impl Owner {
    /// Whether `view` shows the attempt of the session it's of.
    fn current(&self, view: &SessionView, cx: &App) -> bool {
        view.session.as_ref() == Some(&self.session)
            && self.session.read(cx).attempt() == Some(self.attempt)
    }
}

/// Returns the reason a new session would reject `text` and the images in
/// `composer` as a first message. Possible causes are a mistyped command
/// or images the model doesn't support.
fn new_session_refusal(text: &str, composer: &Entity<Composer>, cx: &App) -> Option<String> {
    if let Some(why) = arko::commands::unknown(text, crate::composer::offered_commands()) {
        return Some(why);
    }
    let why = composer.read(cx).image_refusal()?;
    Some(format!(
        "The message wasn’t sent because {why}. Send it without images, or switch to a model that takes them."
    ))
}

/// Returns the draft key for the session ID or the new session key if
/// there's no ID yet.
fn draft_of(session: &Entity<LiveSession>, cx: &App) -> String {
    match session.read(cx).id() {
        Some(id) => id.0.clone(),
        None => drafts::NEW_SESSION.to_string(),
    }
}

/// Appends `back` from a failed send to the session draft `key`
/// regardless of which window sent it. Every window showing the session
/// appends it to its composer except `skip`, the view restoring the text.
fn give_back(key: &str, back: &Outgoing, skip: Option<EntityId>, cx: &mut App) {
    drafts::give_back(key, back, cx);
    let views: Vec<_> = crate::notify::workspaces(cx)
        .into_iter()
        .map(|(window, workspace)| (window, workspace.read(cx).session_view().clone()))
        .filter(|(_, view)| {
            Some(view.entity_id()) != skip && view.read(cx).draft_key(cx).as_deref() == Some(key)
        })
        .collect();
    for (window, view) in views {
        let (key, back) = (key.to_string(), back.clone());
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        // One that moved on meanwhile finds them in the draft.
                        if view.draft_key(cx) == Some(key) {
                            view.take_back(&back, window, cx);
                        }
                    })
                })
                .ok();
        });
    }
}

/// Restores `given` to `session` after the sending window closes if
/// `verdict` indicates refusal or an unknown outcome.
fn give_back_unsent(
    session: &Entity<LiveSession>,
    given: Given,
    verdict: Option<&arko::Verdict>,
    cx: &mut App,
) {
    if !matches!(verdict, Some(arko::Verdict::Refused(_)) | None) {
        return;
    }
    let Some(Unsent { text, images, .. }) = given.into_message() else {
        return;
    };
    let key = draft_of(session, cx);
    give_back(&key, &Outgoing { text, images }, None, cx);
}

/// Returns whether Arko treats `text` as a command. This includes
/// mistyped commands that Arko rejects.
fn reads_as_command(text: &str) -> bool {
    arko::commands::find(text).is_some()
        || arko::commands::unknown(text, arko::commands::of_session()).is_some()
}

/// The source of a new session's initial effort level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffortFrom {
    /// Chosen in the model list or with `/model`.
    Chosen,
    /// The effort the model last ran at.
    LastUsed,
    /// The effort Settings set for new sessions.
    Settings,
    /// xhigh, or the nearest the model takes.
    Default,
}

/// Arko's efforts, lowest first.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// Chooses an effort level as Arko does. Given `efforts` in ascending
/// order, uses `wanted` if supported. Otherwise chooses the highest level
/// below it or the lowest available level if none are lower.
pub fn fit_effort(efforts: &[String], wanted: &str) -> Option<String> {
    if efforts.iter().any(|effort| effort == wanted) {
        return Some(wanted.to_string());
    }
    let rank = |effort: &str| EFFORTS.iter().position(|known| *known == effort);
    let wanted = rank(wanted);
    efforts
        .iter()
        .filter(|effort| rank(effort) < wanted)
        .max_by_key(|effort| rank(effort))
        .or_else(|| efforts.first())
        .cloned()
}

/// OpenRouter data for model lists. Recent selections and Arko's cached
/// catalog supply model details and search results. The list also shows a
/// summary of routing settings.
#[derive(Default)]
struct OpenRouterSeen {
    recent: Vec<crate::backend::Listed>,
    catalog: crate::backend::Catalog,
    summary: Option<String>,
    /// When it was last read, to read it again only after a while.
    read_at: Option<std::time::Instant>,
}

/// The interval between checks of OpenRouter's catalog in the model list.
/// Arko fetches the catalog only if the cached copy is stale.
const OPENROUTER_REREAD: std::time::Duration = std::time::Duration::from_secs(30);
/// How many of OpenRouter's models a search in the model list adds.
pub const OPENROUTER_FOUND: usize = 5;

impl SessionView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| Composer::new(window, cx));
        let dictation = composer.read(cx).dictation().clone();
        let model_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a model"));
        let mut subscriptions = vec![
            cx.subscribe_in(&composer, window, Self::on_composer_event),
            cx.observe_in(&dictation, window, |this, _, window, cx| {
                this.take_held(window, cx)
            }),
            cx.observe_global_in::<prefs::PrefsStore>(window, |this, window, cx| {
                this.sync_expanded(window, cx);
                this.sync_defaults(cx);
            }),
            cx.observe_window_bounds(window, |this, window, cx| this.sync_expanded(window, cx)),
            // Refresh the model list after a key or login changes in Settings.
            // Check again on activation in case the terminal app changed
            // credentials.
            cx.observe_global::<crate::backend::AccountsSeen>(|this, cx| {
                this.session_models.mark_stale();
                this.list_models_again(cx)
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.sync_exposure(window, cx);
                if window.is_window_active() && this.models.shown().is_some() {
                    this.list_models_again(cx);
                }
                if window.is_window_active() {
                    this.forget_last_efforts(cx);
                    this.session_models.mark_stale();
                }
            }),
            cx.observe(&model_filter, |_, _, cx| cx.notify()),
            // Update the gear's tooltip when the user saves OpenRouter
            // settings.
            cx.observe_global::<crate::backend::OpenRouterSaved>(|this, cx| {
                if let Some(saved) = cx.global::<crate::backend::OpenRouterSaved>().settings() {
                    this.openrouter.summary = saved.summary();
                    this.openrouter.recent = saved.recent();
                    cx.notify();
                }
            }),
            cx.on_release(|this, cx| this.window_closed(cx)),
        ];
        let view = cx.entity().downgrade();
        composer.update(cx, |composer, _| {
            composer.set_edits_last(move |cx| {
                view.upgrade()
                    .is_some_and(|view| view.read(cx).edits_last(cx))
            })
        });
        let view = cx.entity().downgrade();
        let window_id = window.window_handle().window_id();
        subscriptions.push(cx.on_window_closed({
            let view = view.clone();
            move |cx, closed| {
                if closed == window_id {
                    view.update(cx, |this, cx| this.window_closed(cx)).ok();
                }
            }
        }));
        drafts::keep_at_quit(
            move |cx| {
                view.update(cx, |this, cx| this.keep_draft(None, cx)).ok();
            },
            cx,
        );
        let mut this = Self {
            renders: 0,
            session: None,
            draft: Draft {
                mode: default_mode(cx),
                ..Draft::default()
            },
            recent_folders: Vec::new(),
            home: cx.global::<HomeFolder>().0.clone(),
            models: Loaded::default(),
            defaults_shown: (settings_model(cx), settings_effort(cx)),
            composer,
            composer_empty: true,
            synced: None,
            held: None,
            width: WidthClass::Wide,
            web_page_open: false,
            panels: Vec::new(),
            trays: Vec::new(),
            presented: true,
            panel_open: false,
            panel_return: None,
            last_key: None,
            composer_rows: (1, crate::composer::MAX_ROWS),
            target: None,
            editing: None,
            find: None,
            model_filter,
            mode_focus: cx.focus_handle().tab_stop(true),
            mode_menu_focus: cx.focus_handle().tab_stop(true),
            model_for_focus: cx.focus_handle().tab_stop(true),
            _session: Vec::new(),
            _subscriptions: subscriptions,
            _draft: None,
            transcripts: Vec::new(),
            closed: false,
            openrouter: OpenRouterSeen::default(),
            reading_openrouter: None,
            last_efforts: std::collections::HashMap::new(),
            session_models: Loaded::default(),
            lists_worker_models: false,
        };
        this.restore_draft(window, cx);
        this.sync_expanded(window, cx);
        this.sync_composer(window, cx);
        this.list_models(cx);
        this
    }

    pub fn draft(&self) -> &Draft {
        &self.draft
    }

    /// Makes the new session a chat or an agent session.
    pub fn set_draft_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.draft.mode != mode {
            self.draft.mode = mode;
            self.list_models(cx);
            self.sync_mentions(cx);
            cx.notify();
        }
    }

    /// Runs the new agent session in `folder`.
    pub fn set_draft_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.draft.folder = Some(folder);
        self.list_models(cx);
        self.sync_mentions(cx);
        cx.notify();
    }

    /// Starts the new session on `model` (as `/model` takes it).
    pub fn set_draft_model(
        &mut self,
        model: String,
        effort: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.draft.model = Some(model);
        self.draft.effort = effort;
        self.sync_image_model(cx);
        cx.notify();
    }

    /// Returns the main agent's model for attached images. Uses the
    /// current session's model or the starting model for a new session.
    fn image_model(&self, cx: &App) -> Option<String> {
        match &self.session {
            Some(session) => {
                let main = &session.read(cx).reading().models.main;
                (!main.is_empty()).then(|| main.clone())
            }
            None => self.draft_model(cx),
        }
    }

    fn sync_image_model(&mut self, cx: &mut Context<Self>) {
        self.see_last_effort(cx);
        let model = self.image_model(cx);
        self.composer
            .update(cx, |composer, cx| composer.set_image_model(model, cx));
    }

    /// Sets the folders offered by Change… from sessions in the sidebar.
    pub fn set_recent_folders(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.recent_folders != folders {
            let before = self.draft_folder();
            self.recent_folders = folders;
            if self.draft_folder() != before {
                self.list_models(cx);
                self.sync_mentions(cx);
            }
            cx.notify();
        }
    }

    /// Returns the folder for a new agent session. Prefers the selected
    /// folder, then the most recent folder, then the home folder.
    pub fn draft_folder(&self) -> Option<PathBuf> {
        self.draft
            .folder
            .clone()
            .or_else(|| self.recent_folders.first().cloned())
            .or_else(|| self.home.clone())
    }

    /// Returns the folder containing the `.env` files for a new agent
    /// session.
    fn models_folder(&self) -> Option<PathBuf> {
        match self.draft.mode {
            Mode::Agent => self.draft_folder(),
            Mode::Chat => None,
        }
    }

    /// Lists the models a new session can start on, in the background,
    /// unless they're listed for its folder already.
    fn list_models(&mut self, cx: &mut Context<Self>) {
        let folder = self.models_folder();
        if self.models.want(&folder) {
            self.list_models_again(cx);
        }
    }

    /// Refreshes available models for a new session in the background.
    /// Access may have changed if a key was added in Settings or in the
    /// terminal app. Keeps the current list visible until the refresh
    /// finishes.
    fn list_models_again(&mut self, cx: &mut Context<Self>) {
        let folder = self.models_folder();
        let backend = cx.global::<SharedBackend>().clone();
        let listing = cx.background_spawn({
            let folder = folder.clone();
            async move { backend.models(folder.as_deref()) }
        });
        self.models.start(folder, |load| {
            cx.spawn(async move |this, cx| {
                let models = listing.await;
                this.update(cx, |this, cx| {
                    if this.models.finish(load, models) {
                        this.sync_image_model(cx);
                        cx.notify();
                    }
                })
                .ok();
            })
        });
    }

    /// Periodically refreshes OpenRouter data in the background when the
    /// model list opens. Loads settings and cached data first, then
    /// fetches the catalog again if stale.
    fn see_openrouter(&mut self, cx: &mut Context<Self>) {
        let due = self
            .openrouter
            .read_at
            .is_none_or(|at| at.elapsed() >= OPENROUTER_REREAD);
        if !due || self.reading_openrouter.is_some() {
            return;
        }
        self.openrouter.read_at = Some(std::time::Instant::now());
        let backend = cx.global::<SharedBackend>().clone();
        let kept = cx.background_spawn({
            let backend = backend.clone();
            async move { (backend.openrouter(), backend.openrouter_models_kept()) }
        });
        self.reading_openrouter = Some(cx.spawn(async move |this, cx| {
            let (settings, catalog) = kept.await;
            this.update(cx, |this, cx| {
                this.openrouter.recent = settings.recent();
                this.openrouter.summary = settings.summary();
                this.openrouter.catalog = catalog;
                cx.notify();
            })
            .ok();
            let catalog = cx
                .background_spawn(async move { backend.openrouter_models(false) })
                .await;
            this.update(cx, |this, cx| {
                this.openrouter.catalog = catalog;
                this.reading_openrouter = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// OpenRouter's model `name` as the models picked lately or the
    /// catalog have it, with its name ("GLM 5") and details.
    fn openrouter_model(&self, name: &str) -> Option<&crate::backend::Listed> {
        self.openrouter
            .recent
            .iter()
            .find(|model| model.name == name)
            .or_else(|| self.openrouter.catalog.get(name))
    }

    /// Returns the starting model for a new session. Prefers the choice
    /// in the chip's popover, then the choice in Settings, then Arko's
    /// selection. Reads the current settings because they can change
    /// while the window is open.
    pub fn draft_model(&self, cx: &App) -> Option<String> {
        self.draft
            .model
            .clone()
            .or_else(|| settings_model(cx))
            .or_else(|| {
                self.models
                    .shown()
                    .and_then(|models| models.default.clone())
            })
    }

    /// Returns the initial effort for the new session's chip. Omits the
    /// default.
    pub fn draft_effort(&self, cx: &App) -> Option<String> {
        let model = self.draft_model(cx)?;
        self.effort_for(&model, cx)
            .filter(|(_, from)| *from != EffortFrom::Default)
            .map(|(effort, _)| effort)
    }

    /// Returns the initial effort for `model` and its source. Prefers the
    /// user's choice, then the last effort used with the model, then
    /// Settings, then xhigh. Adjusts each to a level the model supports.
    /// Returns `None` for models without reasoning.
    pub fn effort_for(&self, model: &str, cx: &App) -> Option<(String, EffortFrom)> {
        let efforts =
            arko::commands::dynamic_choices(&arko::remote::Reading::default(), "/model", &[model]);
        if efforts.is_empty() {
            return None;
        }
        let last = self
            .last_efforts
            .get(model)
            .and_then(Loaded::shown)
            .cloned()
            .flatten();
        let (wanted, from) = match (&self.draft.effort, last, settings_effort(cx)) {
            (Some(chosen), _, _) => (chosen.clone(), EffortFrom::Chosen),
            (None, Some(last), _) => (last, EffortFrom::LastUsed),
            (None, None, Some(set)) => (set, EffortFrom::Settings),
            (None, None, None) => ("xhigh".to_string(), EffortFrom::Default),
        };
        fit_effort(&efforts, &wanted).map(|effort| (effort, from))
    }

    /// Reads the effort the new session's model last ran at, in the
    /// background, unless it was read since the model list last opened.
    /// The effort read before stays meanwhile.
    fn see_last_effort(&mut self, cx: &mut Context<Self>) {
        if self.session.is_some() {
            return;
        }
        let Some(model) = self.draft_model(cx) else {
            return;
        };
        let slot = self.last_efforts.entry(model.clone()).or_default();
        if !slot.want(&()) {
            return;
        }
        let backend = cx.global::<SharedBackend>().clone();
        let reading = cx.background_spawn({
            let model = model.clone();
            async move { backend.last_effort(&model) }
        });
        slot.start((), |load| {
            cx.spawn(async move |this, cx| {
                let effort = reading.await;
                this.update(cx, |this, cx| {
                    let slot = this.last_efforts.entry(model).or_default();
                    let changed = slot.shown() != Some(&effort);
                    if slot.finish(load, effort) && changed {
                        cx.notify();
                    }
                })
                .ok();
            })
        });
    }

    /// Lists the models available to the open session in the background
    /// unless the list is already current for `models`. Keep the previous
    /// list visible while waiting.
    fn see_session_models(&mut self, models: &arko::remote::Models, cx: &mut Context<Self>) {
        if !self.session_models.want(models) {
            return;
        }
        let backend = cx.global::<SharedBackend>().clone();
        let reading = cx.background_spawn({
            let models = models.clone();
            async move { backend.session_models(&models) }
        });
        self.session_models.start(models.clone(), |load| {
            cx.spawn(async move |this, cx| {
                let choices = reading.await;
                this.update(cx, |this, cx| {
                    if this.session_models.finish(load, choices) {
                        cx.notify();
                    }
                })
                .ok();
            })
        });
    }

    /// Invalidates cached effort levels so the next lookup reflects
    /// sessions run here or elsewhere.
    fn forget_last_efforts(&mut self, cx: &mut Context<Self>) {
        self.last_efforts.values_mut().for_each(Loaded::mark_stale);
        self.see_last_effort(cx);
    }

    /// Draws again when the model or effort Settings set for new sessions
    /// changed, since a new session's chip shows them.
    fn sync_defaults(&mut self, cx: &mut Context<Self>) {
        let defaults = (settings_model(cx), settings_effort(cx));
        if defaults != self.defaults_shown {
            self.defaults_shown = defaults;
            if self.session.is_none() {
                self.sync_image_model(cx);
                cx.notify();
            }
        }
    }

    /// Returns the empty transcript label ("New agent session in
    /// ~/src/arko" or "New chat"). Returns `None` once a session opens.
    pub fn draft_line(&self) -> Option<String> {
        if self.session.is_some() {
            return None;
        }
        Some(match self.draft.mode {
            Mode::Chat => "New chat".to_string(),
            Mode::Agent => match self.draft_folder() {
                Some(folder) => format!(
                    "New agent session in {}",
                    shown_folder(&folder, self.home.as_deref())
                ),
                None => "New agent session".to_string(),
            },
        })
    }

    pub fn live_session(&self) -> Option<&Entity<LiveSession>> {
        self.session.as_ref()
    }

    /// Returns the open session's entry for the window title and tests.
    pub fn session(&self, cx: &App) -> Option<SessionEntry> {
        let session = self.session.as_ref()?.read(cx);
        Some(SessionEntry {
            id: session
                .id()
                .cloned()
                .unwrap_or_else(|| crate::backend::SessionId(String::new())),
            title: session.title().to_string(),
            mode: session.mode(),
            workspace: session.workspace().cloned(),
            model: session.model().to_string(),
            main_model: session.reading().models.main.clone(),
            created: std::time::SystemTime::now(),
            last_active: None,
            conversations: Vec::new(),
            holder: None,
            had_workers: !session.workers().is_empty(),
        })
    }

    /// The key the composer's draft is kept under.
    fn draft_key(&self, cx: &App) -> Option<String> {
        match &self.session {
            None => Some(drafts::NEW_SESSION.to_string()),
            Some(session) => session.read(cx).id().map(|id| id.0.clone()),
        }
    }

    /// Saves the draft when the window closes and marks the session as no
    /// longer visible here. Turns that end out of sight now count as
    /// unseen activity.
    fn window_closed(&mut self, cx: &mut App) {
        self.keep_draft(None, cx);
        self.closed = true;
        self._session.clear();
        if let Some(session) = self.session.take() {
            session.update(cx, |session, cx| session.set_shown(false, cx));
        }
    }

    /// Returns the composer draft or the draft set aside during an edit.
    /// Includes text held during recording.
    fn users_draft(&self, cx: &App) -> Outgoing {
        let draft = match &self.editing {
            Some(editing) => Outgoing {
                text: editing.draft.clone(),
                images: editing.images.clone(),
            },
            None => self.composer.read(cx).draft(cx),
        };
        match &self.held {
            Some(held) => drafts::with_back(draft, held),
            None => draft,
        }
    }

    /// Keeps the user's draft as its session's ([`drafts::save`]), `sent`
    /// being what a send just took from the composer.
    fn keep_draft(&mut self, sent: Option<&Outgoing>, cx: &mut App) {
        self._draft = None;
        if self.closed {
            return;
        }
        let Some(key) = self.draft_key(cx) else {
            return;
        };
        let draft = self.users_draft(cx);
        let kept = match self.synced.take() {
            Some((synced, kept)) if synced == key => kept,
            _ => Outgoing::default(),
        };
        drafts::save(&key, &draft, &kept, sent, cx);
        self.synced = Some((key, draft));
    }

    /// Appends `back` to the session draft unless the text is already
    /// there ([`drafts::with_back`]). During an edit the text goes into
    /// the draft the composer will restore after editing. During
    /// recording the composer keeps its current contents and takes the
    /// text once recording ends.
    fn take_back(&mut self, back: &Outgoing, window: &mut Window, cx: &mut Context<Self>) {
        let own = self.users_draft(cx);
        let draft = drafts::with_back(own.clone(), back);
        // What the window last kept takes them as the stored draft did, so
        // one with nothing new of its own still has nothing new, and a send
        // of them empties the stored draft. That holds when the composer
        // already shows the words too.
        let key = self.draft_key(cx);
        if let Some((synced, kept)) = &mut self.synced
            && Some(&*synced) == key.as_ref()
        {
            *kept = drafts::with_back(std::mem::take(kept), back);
        }
        if drafts::same(&draft, &own) {
            return;
        }
        let recording = self.composer.read(cx).dictation().read(cx).is_recording(cx);
        if self.editing.is_none() && recording {
            self.held = Some(drafts::with_back(
                self.held.take().unwrap_or_default(),
                back,
            ));
        } else {
            self.put_draft(draft, window, cx);
        }
        cx.notify();
    }

    /// Gives the composer the words held for a recording, once it ended.
    fn take_held(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let recording = self.composer.read(cx).dictation().read(cx).is_recording(cx);
        if self.held.is_some() && !recording {
            let draft = self.users_draft(cx);
            self.put_draft(draft, window, cx);
            cx.notify();
        }
    }

    /// Stores `draft` including text held during recording. Updates the
    /// composer or the draft set aside during an edit.
    fn put_draft(&mut self, draft: Outgoing, window: &mut Window, cx: &mut Context<Self>) {
        self.held = None;
        match &mut self.editing {
            Some(editing) => {
                editing.draft = draft.text;
                editing.images = draft.images;
            }
            None => {
                self.composer_empty = draft.text.is_empty() && draft.images.is_empty();
                self.composer
                    .update(cx, |composer, cx| composer.restore(draft, window, cx));
            }
        }
    }

    fn restore_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The draft it shows has the words held for a recording.
        self.held = None;
        let key = self.draft_key(cx);
        let draft = key
            .as_deref()
            .and_then(|key| drafts::get(key, cx))
            .unwrap_or_default();
        self.composer_empty = draft.text.is_empty() && draft.images.is_empty();
        self.composer
            .update(cx, |composer, cx| composer.restore(draft, window, cx));
        self.synced = key.map(|key| (key, self.users_draft(cx)));
    }

    /// Shows `session` or a new session for `None`. The composer saves
    /// the previous draft and restores the draft for the new selection.
    pub fn set_session(
        &mut self,
        session: Option<Entity<LiveSession>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.as_ref().map(Entity::entity_id) == session.as_ref().map(Entity::entity_id) {
            return;
        }
        // The draft kept for the session left is what was there before
        // an edit.
        self.end_edit(window, cx);
        self.close_find(window, cx);
        self.keep_draft(None, cx);
        if let Some(tray) = self.kept_tray().cloned() {
            tray.update(cx, |tray, cx| tray.set_exposed(false, cx));
        }
        if let Some(old) = self.session.take() {
            old.update(cx, |old, cx| old.set_shown(false, cx));
        }
        self._session.clear();
        self.close_panel(window, cx);
        self.target = None;
        self.session = session;
        if let Some(session) = &self.session {
            session.update(cx, |session, cx| session.set_shown(true, cx));
            self._session
                .push(cx.observe_in(session, window, |this, _, window, cx| {
                    this.sync_questions(window, cx);
                    this.sync_approvals(window, cx);
                    this.sync_composer(window, cx);
                    this.sync_transcript(window, cx);
                    cx.notify();
                }));
        }
        self.restore_draft(window, cx);
        self.sync_questions(window, cx);
        self.sync_approvals(window, cx);
        self.sync_composer(window, cx);
        self.sync_transcript(window, cx);
        cx.notify();
    }

    /// Prepares the displayed session's transcript. Reuses the cached
    /// transcript or creates one when the feed becomes available.
    /// Reopening the session creates a new transcript.
    fn sync_transcript(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Sessions that ended don't come back.
        self.transcripts.retain(|kept| {
            LiveSessions::all(cx)
                .iter()
                .any(|session| session.entity_id() == kept.session)
        });
        let Some(session) = self.session.clone() else {
            return;
        };
        // (The feed is the link's, or in tests one the session follows with
        // no engine.)
        let (opening, feed, images) = {
            let session = session.read(cx);
            (
                session.opening(),
                session.feed().cloned(),
                session.link().map(|link| link.images.clone()),
            )
        };
        let Some(feed) = feed else {
            return;
        };
        let found = self
            .transcripts
            .iter()
            .position(|kept| kept.session == session.entity_id() && kept.opening == opening);
        let kept = match found {
            Some(index) => self.transcripts.remove(index),
            None => {
                self.transcripts
                    .retain(|kept| kept.session != session.entity_id());
                let view = cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    // The thumbnails of the session's images.
                    if let Some(images) = images {
                        view.set_images(images, cx);
                    }
                    view
                });
                let events = cx.subscribe_in(&view, window, Self::on_transcript_event);
                KeptTranscript {
                    session: session.entity_id(),
                    opening,
                    view,
                    _events: events,
                }
            }
        };
        // Its running calls that can move to the background offer to, and
        // its workers' cards name the models that aren't the usual ones.
        let reading = session.read(cx).reading().clone();
        let usual = Usual::of(&reading.models);
        kept.view.update(cx, |view, cx| {
            view.set_movable(&reading.movable, cx);
            view.set_usual(&usual, cx);
        });
        self.transcripts.push(kept);
        if self.transcripts.len() > KEPT_TRANSCRIPTS {
            self.transcripts.remove(0);
        }
    }

    /// Returns the displayed transcript once the session feed is
    /// available.
    pub fn transcript(&self, cx: &App) -> Option<&Entity<TranscriptView>> {
        let session = self.session.as_ref()?;
        let opening = session.read(cx).opening();
        self.transcripts
            .iter()
            .rev()
            .find(|kept| kept.session == session.entity_id() && kept.opening == opening)
            .map(|kept| &kept.view)
    }

    pub fn set_width(&mut self, width: WidthClass, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            cx.notify();
        }
    }

    /// Sets whether the status bar's Web page popover is open. When open
    /// it shows pending device requests instead of the card above the
    /// message box.
    pub fn set_web_page_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.web_page_open != open {
            self.web_page_open = open;
            cx.notify();
        }
    }

    /// Counts how often this view has drawn for tests and measurements.
    pub fn render_count(&self) -> usize {
        self.renders
    }

    /// Returns the composer.
    pub fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }

    /// Returns the model list search field for tests.
    #[cfg(test)]
    pub fn model_filter(&self) -> &Entity<InputState> {
        &self.model_filter
    }

    pub fn focus_composer(&self, window: &mut Window, cx: &mut App) {
        let textarea = self.composer.read(cx).textarea().clone();
        textarea.update(cx, |textarea, cx| textarea.focus(window, cx));
    }

    /// Returns the mode shown on the composer chip for the open or new
    /// session.
    fn mode(&self, cx: &App) -> Mode {
        self.session
            .as_ref()
            .map_or(self.draft.mode, |session| session.read(cx).mode())
    }

    /// Returns the answer panel while visible (tests and screenshots).
    #[doc(hidden)]
    pub fn answer_panel(&self) -> Option<&Entity<AnswerPanel>> {
        self.panel().filter(|_| self.panel_open)
    }

    /// The shown session's answer panel, open or not.
    fn panel(&self) -> Option<&Entity<AnswerPanel>> {
        let session = self.session.as_ref()?.entity_id();
        self.panels
            .iter()
            .find(|kept| kept.session.entity_id() == session)
            .map(|kept| &kept.view)
    }

    /// Returns open questions attached to the composer for the next
    /// message to answer.
    fn attached(&self, cx: &App) -> Vec<String> {
        self.session
            .as_ref()
            .map(|session| session.read(cx).attached_questions())
            .unwrap_or_default()
    }

    /// Returns open questions that are neither attached nor in the panel
    /// and whether any are new. A chip above the composer represents
    /// these questions.
    fn waiting_questions(&self, cx: &App) -> (Vec<arko::questions::AgentQuestion>, bool) {
        let Some(session) = &self.session else {
            return (Vec::new(), false);
        };
        if self.panel_open {
            return (Vec::new(), false);
        }
        let session = session.read(cx);
        let attached = session.attached_questions();
        let unseen = session.unseen_questions();
        let waiting: Vec<arko::questions::AgentQuestion> = session
            .open_questions()
            .into_iter()
            .filter(|question| !attached.contains(&question.id))
            .cloned()
            .collect();
        let new = waiting.iter().any(|question| unseen.contains(&question.id));
        (waiting, new)
    }

    /// Checks whether the composer contains text or received a recent
    /// keystroke. Either counts as typing.
    fn typing(&self, cx: &App) -> bool {
        let now = cx.background_executor().now();
        !self.composer_empty
            || self.editing.is_some()
            || self
                .last_key
                .is_some_and(|key| now.saturating_duration_since(key) < TYPING_REST)
    }

    /// Updates the answer panel to show open questions. Opens it
    /// automatically for new questions unless the user is typing.
    fn sync_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The panels of sessions that ended go with them.
        self.panels.retain(|kept| {
            kept.session
                .upgrade()
                .is_some_and(|session| *session.read(cx).phase() != Phase::Ended)
        });
        let Some(session) = self.session.clone() else {
            return;
        };
        let open: Vec<arko::questions::AgentQuestion> = session
            .read(cx)
            .open_questions()
            .into_iter()
            .cloned()
            .collect();
        // The question with the keyboard (its field or a chip), if it is no
        // longer open.
        let left = self
            .answer_panel()
            .and_then(|panel| panel.read(cx).focused_question(window, cx))
            .filter(|id| !open.iter().any(|question| question.id == *id));
        // Another client or the agent answered this question. Keep the
        // user in the field they're typing in instead of advancing.
        let elsewhere = left.as_ref().is_some_and(|id| {
            !session
                .read(cx)
                .reading()
                .questions
                .iter()
                .any(|question| question.id == *id)
        });
        if elsewhere {
            self.close_panel(window, cx);
            window.push_notification("That question is no longer open.", cx);
        }
        if open.is_empty() {
            self.close_panel(window, cx);
            self.panels
                .retain(|kept| kept.session.entity_id() != session.entity_id());
            return;
        }
        let panel = match self.panel() {
            Some(panel) => panel.clone(),
            None => {
                let panel = cx.new(AnswerPanel::new);
                self.panels.push(KeptPanel {
                    session: session.downgrade(),
                    view: panel.clone(),
                    _events: cx.subscribe_in(&panel, window, Self::on_panel_event),
                });
                panel
            }
        };
        panel.update(cx, |panel, cx| panel.set_questions(open, window, cx));
        // The next message answers only the questions already attached.
        // Keep new questions in the chip until then.
        let attached = !session.read(cx).attached_questions().is_empty();
        if !self.panel_open
            && !session.read(cx).unseen_questions().is_empty()
            && !self.typing(cx)
            && !attached
        {
            self.panel_open = true;
            self.sync_composer(window, cx);
            cx.notify();
        }
        if self.panel_open {
            session.update(cx, |session, _| session.see_questions());
        }
    }

    /// Opens or focuses the answer panel (Alt+Q).
    pub fn answer_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_panel(None, window, cx);
    }

    /// Opens and focuses the answer panel at the open questions for
    /// transcript card `item` after a click on its heading. Falls back to
    /// the first question.
    pub(crate) fn open_panel(
        &mut self,
        item: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .session
            .as_ref()
            .is_some_and(|session| !session.read(cx).open_questions().is_empty());
        if !open {
            window.push_notification("No open questions.", cx);
            return;
        }
        self.panel_open = true;
        self.sync_questions(window, cx);
        self.sync_composer(window, cx);
        let Some(panel) = self.panel().cloned() else {
            return;
        };
        if !panel.read(cx).contains_focus(window, cx) {
            self.panel_return = window.focused(cx);
            if item.is_none() {
                panel.update(cx, |panel, cx| panel.focus(window, cx));
            }
        }
        if let Some(item) = item {
            panel.update(cx, |panel, cx| panel.focus_card(item, window, cx));
        }
        cx.notify();
    }

    /// Hides the answer panel, and gives the keyboard back if it had it.
    fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.panel_open {
            return;
        }
        self.panel_open = false;
        let had_focus = self
            .panel()
            .is_some_and(|panel| panel.read(cx).contains_focus(window, cx));
        let back = self.panel_return.take();
        if had_focus {
            match back {
                Some(back) => window.focus(&back, cx),
                None => self.focus_composer(window, cx),
            }
        }
        self.sync_composer(window, cx);
        cx.notify();
    }

    /// Closes the panel and attaches open questions to the composer's
    /// next message ("Answer in chat" or Esc). Always moves focus to the
    /// composer regardless of where the panel opened.
    fn answer_in_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            session.update(cx, |session, cx| session.attach_questions(cx));
        }
        self.panel_return = None;
        self.panel_open = false;
        self.focus_composer(window, cx);
        self.sync_composer(window, cx);
        cx.notify();
    }

    fn on_panel_event(
        &mut self,
        panel: &Entity<AnswerPanel>,
        event: &AnswerPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.clone() else {
            return;
        };
        match event {
            AnswerPanelEvent::Send => {
                let answers = panel.read(cx).answers(cx);
                let ids = answers.ids();
                let sent = session.update(cx, |session, cx| {
                    session.send(arko::Input::AnswerQuestions(answers.clone()), cx)
                });
                match sent {
                    Ok(sent) => {
                        panel.update(cx, |panel, cx| panel.sent(&ids, cx));
                        self.close_panel(window, cx);
                        self.follow(session, sent, Given::Answers(answers), window, cx);
                    }
                    Err(why) => window.push_notification(why, cx),
                }
            }
            AnswerPanelEvent::AnswerInChat => self.answer_in_chat(window, cx),
            AnswerPanelEvent::Close => self.close_panel(window, cx),
        }
    }

    /// Returns the approval tray while it has pending requests (tests and
    /// screenshots).
    #[doc(hidden)]
    pub fn approval_tray(&self, cx: &App) -> Option<&Entity<ApprovalTray>> {
        self.kept_tray()
            .filter(|tray| !tray.read(cx).requests().is_empty())
    }

    /// The shown session's approval tray, whether or not requests wait.
    fn kept_tray(&self) -> Option<&Entity<ApprovalTray>> {
        let session = self.session.as_ref()?.entity_id();
        self.trays
            .iter()
            .find(|kept| kept.session.entity_id() == session)
            .map(|kept| &kept.view)
    }

    /// Updates the approval tray with pending requests and hides it when
    /// none remain.
    fn sync_approvals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The trays of sessions that ended go with them.
        self.trays.retain(|kept| {
            kept.session
                .upgrade()
                .is_some_and(|session| *session.read(cx).phase() != Phase::Ended)
        });
        let Some(session) = self.session.clone() else {
            return;
        };
        let (requests, waiting) = {
            let live = session.read(cx);
            let requests: Vec<arko::approvals::ApprovalRequest> =
                live.approvals().into_iter().cloned().collect();
            let waiting = live
                .reading()
                .approvals
                .iter()
                .map(|request| request.id.clone())
                .collect();
            (requests, waiting)
        };
        let tray = match self.kept_tray() {
            Some(tray) => tray.clone(),
            None => {
                let tray = cx.new(ApprovalTray::new);
                self.trays.push(KeptTray {
                    session: session.downgrade(),
                    view: tray.clone(),
                    _events: cx.subscribe_in(&tray, window, Self::on_tray_event),
                });
                tray
            }
        };
        let had_focus = requests.is_empty() && tray.read(cx).contains_focus(window, cx);
        let (message, engine) = {
            let live = session.read(cx);
            (live.message_switch().clone(), live.engine_attempt())
        };
        tray.update(cx, |tray, cx| {
            tray.set_requests(requests, &waiting, &message, engine, cx)
        });
        self.sync_exposure(window, cx);
        // (An expanded composer gives the tray room.)
        self.sync_expanded(window, cx);
        if had_focus {
            self.focus_composer(window, cx);
        }
    }

    /// Sets whether this view is visible. Pass `false` while Settings
    /// replaces it.
    pub fn set_presented(&mut self, presented: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.presented = presented;
        self.sync_exposure(window, cx);
    }

    /// Updates the approval reading guard. The tray is visible only when
    /// the active window shows this session view.
    fn sync_exposure(&self, window: &Window, cx: &mut App) {
        let exposed = self.presented && window.is_window_active();
        if let Some(tray) = self.kept_tray().cloned() {
            tray.update(cx, |tray, cx| tray.set_exposed(exposed, cx));
        }
    }

    /// Checks whether the message box has text to include in an approval
    /// answer.
    fn composer_has_text(&self, cx: &App) -> bool {
        !self.composer.read(cx).text(cx).trim().is_empty()
    }

    /// The shown session's Include message follows the message box's
    /// words.
    fn sync_include_message(&self, cx: &mut App) {
        let has_text = self.composer_has_text(cx);
        if let Some(session) = &self.session {
            session.update(cx, |session, cx| session.message_edited(has_text, cx));
        }
    }

    /// Include message as the message box's words are taken now, to give
    /// back with them.
    fn message_switch(&self, cx: &mut App) -> Option<arko::approvals::MessageSwitch> {
        self.sync_include_message(cx);
        let session = self.session.as_ref()?;
        Some(session.read(cx).message_switch().clone())
    }

    /// Answers requests that have been visible for at least half a
    /// second. Mod+Shift+A approves the checked requests and rejects the
    /// rest. Mod+Shift+R rejects all eligible requests.
    ///
    /// With Include message on, sends the message text with the answer
    /// and clears the text. Leaves it in place during recording, while
    /// editing a message, or while writing to a worker.
    pub fn answer_approvals(&mut self, approve: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(session), Some(tray)) = (self.session.clone(), self.approval_tray(cx).cloned())
        else {
            window.push_notification("No approvals wait.", cx);
            return;
        };
        if tray.read(cx).ready(cx).is_empty() {
            window.push_notification("Requests show for half a second before you can answer.", cx);
            return;
        }
        // Dictation can add words without an edit event. Read the current
        // text too.
        let message = self.message_switch(cx);
        let takes_words = self.editing.is_none()
            && self.target.is_none()
            && message.as_ref().is_some_and(|message| message.includes());
        let words = if takes_words {
            self.composer
                .read(cx)
                .to_send(cx)
                .map(|draft| draft.text)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let (answers, selection) = {
            let tray = tray.read(cx);
            (tray.answers(approve, &words, cx), tray.selection())
        };
        let sent = session.update(cx, |session, cx| {
            session.send(arko::Input::AnswerApprovals(answers.clone()), cx)
        });
        let sent = match sent {
            Ok(sent) => sent,
            Err(why) => {
                window.push_notification(why, cx);
                return;
            }
        };
        // The words come back as typed, and the tray's checks as they were,
        // should Arko refuse the answer. The images stay in the composer.
        let words = answers.words.is_some().then(|| {
            self.composer
                .update(cx, |composer, cx| composer.set_text("", window, cx));
            let sent = Outgoing {
                text: words.clone(),
                images: Vec::new(),
            };
            self.keep_draft(Some(&sent), cx);
            Unsent {
                text: words,
                images: Vec::new(),
                target: None,
                to_worker: false,
                answers: Vec::new(),
                left: Left::of(self.composer.read(cx), cx),
                message,
            }
        });
        self.follow(
            session,
            sent,
            Given::Approvals { selection, words },
            window,
            cx,
        );
        // The tray goes, and the keyboard goes back to the message box if
        // the tray had it.
        self.sync_approvals(window, cx);
        cx.notify();
    }

    /// Moves focus between the approval tray and the message box (Alt+A).
    pub fn focus_approvals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tray) = self.approval_tray(cx).cloned() else {
            window.push_notification("No approvals wait.", cx);
            return;
        };
        if tray.read(cx).contains_focus(window, cx) {
            self.focus_composer(window, cx);
        } else {
            tray.update(cx, |tray, cx| tray.focus(window, cx));
        }
    }

    fn on_tray_event(
        &mut self,
        _: &Entity<ApprovalTray>,
        event: &TrayEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TrayEvent::Answer { approve } => self.answer_approvals(*approve, window, cx),
            TrayEvent::Leave => self.focus_composer(window, cx),
            TrayEvent::FlipMessage => {
                if let Some(session) = &self.session {
                    session.update(cx, |session, cx| session.flip_message(cx));
                }
            }
        }
    }

    /// Dismisses the questions represented by the chip ("Not now"). The
    /// agent continues with its defaults.
    fn dismiss_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shown, _) = self.waiting_questions(cx);
        let ids: Vec<String> = shown.into_iter().map(|question| question.id).collect();
        let Some(session) = self.session.clone().filter(|_| !ids.is_empty()) else {
            return;
        };
        match session.update(cx, |session, cx| {
            session.send(arko::Input::DismissQuestions(ids), cx)
        }) {
            Ok(sent) => self.follow(session, sent, Given::Nothing, window, cx),
            Err(why) => window.push_notification(why, cx),
        }
        cx.notify();
    }

    /// Returns the placeholder for an empty composer.
    pub fn placeholder(&self, cx: &App) -> SharedString {
        let Some(session) = &self.session else {
            return "Message Arko".into();
        };
        if let Some(target) = &self.target {
            return format!("Message {target}").into();
        }
        let attached = session.read(cx).attached_questions().len();
        let session = session.read(cx);
        if attached == 1 {
            "Answer Arko’s question".into()
        } else if attached > 1 {
            "Answer Arko’s questions".into()
        } else if session.is_working() && !session.is_reporting() {
            "Add to the task while Arko works".into()
        } else {
            "Message Arko".into()
        }
    }

    /// Returns the worker receiving messages from the composer, if any.
    pub fn target(&self) -> Option<&SharedString> {
        self.target.as_ref()
    }

    /// Directs the composer to worker `target` (`/message r1 …`) or back
    /// to the main agent (`None`).
    pub fn set_target(
        &mut self,
        target: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.target != target {
            // Esc cancels either a worker message or an edit. Only one mode
            // can be active.
            if target.is_some() {
                self.end_edit(window, cx);
            }
            self.target = target;
            self.sync_composer(window, cx);
            cx.notify();
        }
    }

    /// Updates the composer's placeholder, slash menu completions, and Esc
    /// behavior for stopping a turn based on session state.
    fn sync_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = self.placeholder(cx);
        let (reading, working) = match &self.session {
            Some(session) => {
                let session = session.read(cx);
                (session.reading().clone(), session.is_working())
            }
            None => (Arc::default(), false),
        };
        let agent = self.mode(cx) == Mode::Agent;
        let cancellable = self.target.is_some() || self.editing.is_some() || self.panel_open;
        // (An expanded composer gives the answer panel room.)
        self.sync_expanded(window, cx);
        let session = self.session.as_ref().map(Entity::downgrade);
        self.composer.update(cx, |composer, cx| {
            composer.set_placeholder(&placeholder, window, cx);
            composer.set_session_state(reading, working, agent);
            composer.set_cancellable(cancellable);
            composer
                .dictation()
                .update(cx, |dictation, _| dictation.set_session(session));
        });
        self.sync_image_model(cx);
        self.sync_mentions(cx);
    }

    /// "@" in the composer mentions the files of the folder an agent works
    /// in (the session's, or the new session's), and nothing in a chat.
    fn sync_mentions(&mut self, cx: &mut Context<Self>) {
        let folder = match self.mode(cx) {
            Mode::Chat => None,
            Mode::Agent => match &self.session {
                Some(session) => session.read(cx).workspace().cloned(),
                None => self.draft_folder(),
            },
        };
        self.composer
            .update(cx, |composer, _| composer.set_mention_folder(folder));
    }

    /// Returns the minimum transcript height ([`TRANSCRIPT_LEAST`]).
    /// Reduces it in short windows to leave the composer at its minimum
    /// and keep a complete row or button accessible in the answer panel,
    /// device card, and approval tray.
    fn transcript_least(&self, window: &Window, cx: &App) -> Pixels {
        let rem = window.rem_size();
        let least = rem * TRANSCRIPT_LEAST;
        if !self.stacked(cx) {
            return least;
        }
        stack_room(window).clamp(px(0.), least)
    }

    /// Checks whether the answer panel, device card, or approval tray is
    /// above the composer.
    fn stacked(&self, cx: &App) -> bool {
        self.answer_panel().is_some()
            || self.approval_tray(cx).is_some()
            || self.device_card_shows(cx)
    }

    /// Checks whether a device is waiting and its card belongs above the
    /// composer rather than in the Web page popover.
    fn device_card_shows(&self, cx: &App) -> bool {
        !self.web_page_open
            && self
                .session
                .as_ref()
                .is_some_and(|session| crate::devices::DeviceCard::shows(session, cx))
    }

    /// Sizes the expanded composer to about 45% of the window. Otherwise
    /// it grows with its text. With a panel, device card, or approval tray
    /// above it, the expanded composer uses at most a quarter of the
    /// window. Both modes can shrink to one line to leave room for the
    /// transcript and a complete row or buttons above the composer.
    fn sync_expanded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stacked = self.stacked(cx);
        let rem = f32::from(window.rem_size());
        let line = rem * 1.5;
        let height = f32::from(window.viewport_size().height);
        let room = height - rem * (TRANSCRIPT_LEAST + STACKED_LEAST + AROUND_THE_TEXT);
        let fits = |tall: f32| (tall / line).floor().max(1.) as usize;
        let expanded = prefs::get(cx).input.composer_expanded;
        let rows = match (expanded, stacked) {
            (true, false) => {
                let rows = fits(height * 0.45).max(3);
                (rows, rows)
            }
            (true, true) => {
                let rows = fits((height * 0.25).min(room));
                (rows, rows)
            }
            (false, false) => (1, crate::composer::MAX_ROWS),
            (false, true) => (1, fits(room).min(crate::composer::MAX_ROWS)),
        };
        if rows != self.composer_rows {
            self.composer_rows = rows;
            self.composer
                .update(cx, |composer, cx| composer.set_rows(rows, cx));
            cx.notify();
        }
    }

    fn on_composer_event(
        &mut self,
        _: &Entity<Composer>,
        event: &ComposerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposerEvent::Submit(outgoing) => self.send(outgoing.clone(), window, cx),
            ComposerEvent::Stop => self.stop(window, cx),
            ComposerEvent::Cancel => self.cancel(window, cx),
            ComposerEvent::Follow => {
                if let Some(transcript) = self.transcript(cx).cloned() {
                    transcript.update(cx, |transcript, cx| transcript.follow_here(cx));
                }
            }
            ComposerEvent::EditLast => {
                if let Some(last) = self
                    .transcript(cx)
                    .and_then(|transcript| transcript.read(cx).last_message())
                {
                    self.edit_message(last, window, cx);
                }
            }
            ComposerEvent::Replaced => self.sync_include_message(cx),
            ComposerEvent::Edited => {
                self.sync_include_message(cx);
                let composer = self.composer.read(cx);
                let empty =
                    composer.textarea().read(cx).text().len() == 0 && composer.images().is_empty();
                if empty != self.composer_empty {
                    self.composer_empty = empty;
                    cx.notify();
                }
                // Clearing the composer on send doesn't count as typing.
                if !empty {
                    self.last_key = Some(cx.background_executor().now());
                }
                // The draft is kept once typing rests.
                self._draft = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DRAFT_REST).await;
                    this.update(cx, |this, cx| this.keep_draft(None, cx)).ok();
                }));
            }
        }
    }

    /// Handles Esc in a cancellable composer mode by ending the edit or
    /// switching the recipient back to the main agent.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Close the answer panel first to match Esc inside the panel.
        if self.panel_open {
            self.answer_in_chat(window, cx);
        } else if self.editing.is_some() {
            self.end_edit(window, cx);
        } else {
            self.set_target(None, window, cx);
        }
    }

    fn on_transcript_event(
        &mut self,
        _: &Entity<TranscriptView>,
        event: &TranscriptEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TranscriptEvent::OpenWorker(id) => cx.emit(SessionViewEvent::OpenWorker(id.clone())),
            TranscriptEvent::Edit(item) => self.edit_message(*item, window, cx),
            TranscriptEvent::Regenerate => self.regenerate(window, cx),
            TranscriptEvent::Branch(item) => self.branch_from(Some(*item), window, cx),
            TranscriptEvent::Leave => self.focus_composer(window, cx),
            TranscriptEvent::OpenQuestions(item) => self.open_panel(Some(*item), window, cx),
            TranscriptEvent::MoveToBackground(item) => {
                if let Some(session) = &self.session {
                    session.update(cx, |session, cx| session.move_call(*item, cx));
                }
            }
            TranscriptEvent::StopJob(job) => {
                if let Some(session) = &self.session {
                    session.update(cx, |session, cx| session.stop_job(job, cx));
                }
            }
            TranscriptEvent::FindStatus(status) => {
                if let Some(find) = &mut self.find {
                    find.status = *status;
                    cx.notify();
                }
            }
        }
    }

    /// Exports the displayed conversation as Markdown to a file the user
    /// chooses (Export as Markdown…).
    pub fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self
            .transcript(cx)
            .is_some_and(|transcript| !transcript.read(cx).export_items().is_empty());
        let Some(live) = self.session.clone().filter(|_| shown) else {
            window.push_notification("There is no conversation to export yet.", cx);
            return;
        };
        let session = live.read(cx);
        let header = crate::export::Header {
            title: session.title().to_string(),
            mode: session.mode().label().to_string(),
            model: session.model().to_string(),
            folder: session
                .workspace()
                .map(|folder| shown_folder(folder, self.home.as_deref())),
            when: crate::figures::date_and_time(
                crate::figures::now_ms(),
                &crate::figures::Times::of(cx),
            ),
            starts_partway: false,
        };
        let root = cx
            .global::<crate::backend::SharedBackend>()
            .data_root()
            .to_path_buf();
        // The session reads it once nothing can still add to it, or says
        // when to export instead.
        let reading = session.saved_conversation(root, cx);
        let epoch = session.input_epoch();
        let exporting = cx.background_spawn(async move {
            let saved = reading.await?;
            Ok::<_, String>(crate::export::with_saved(header, saved))
        });
        let folder = crate::export::folder(
            session.workspace().map(PathBuf::as_path),
            self.home.as_deref(),
        );
        let name = crate::export::file_name(session.title());
        cx.spawn_in(window, async move |this, cx| {
            let exported = exporting.await.and_then(|export| {
                // The view went to another session, or this app sent the
                // session something since it was read.
                let current = this
                    .read_with(cx, |view, cx| {
                        view.session.as_ref() == Some(&live) && live.read(cx).input_epoch() == epoch
                    })
                    .unwrap_or(false);
                current.then_some(export).ok_or_else(|| {
                    "The conversation changed while it was read. Export it again.".to_string()
                })
            });
            let (text, starts_partway) = match exported {
                Ok(export) => export,
                Err(why) => {
                    cx.update(|window, cx| {
                        window.push_notification(
                            gpui_kit::component::notification::Notification::error(format!(
                                "Couldn’t export the conversation. {}",
                                crate::backend::sentence(&why)
                            )),
                            cx,
                        );
                    })
                    .ok();
                    return;
                }
            };
            let Ok(chosen) = cx.update(|_, cx| cx.prompt_for_new_path(&folder, Some(&name))) else {
                return;
            };
            let export = Export {
                text,
                starts_partway,
            };
            let answer = chosen
                .await
                .map_err(|_| "it closed without an answer".to_string());
            let path = match answer.and_then(|chosen| chosen.map_err(|error| error.to_string())) {
                Ok(Some(path)) => path,
                // Cancelled.
                Ok(None) => return,
                Err(why) => {
                    let instead = cx
                        .background_spawn(async move { crate::export::free_path(&folder, &name) })
                        .await;
                    this.update_in(cx, |this, window, cx| {
                        this.offer_export_to(export, instead, why, window, cx)
                    })
                    .ok();
                    return;
                }
            };
            cx.update(|window, cx| write_export(export, path, window, cx))
                .ok();
        })
        .detach();
    }

    /// Offers to save the export at `path` if the save dialog couldn't
    /// open, for example on Linux without a desktop portal.
    pub(crate) fn offer_export_to(
        &mut self,
        export: Export,
        path: PathBuf,
        why: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let description = format!(
            "The save dialog couldn’t open ({why}). Save the conversation as {} instead?",
            path.display()
        );
        let export = Rc::new(RefCell::new(Some(export)));
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (export, path) = (export.clone(), path.clone());
            dialog
                .title("Export as Markdown")
                .description(description.clone())
                .confirm()
                .ok_text("Save")
                .on_ok(move |_, window, cx| {
                    if let Some(export) = export.borrow_mut().take() {
                        write_export(export, path.clone(), window, cx);
                    }
                    true
                })
        });
    }

    /// Moves focus between transcript rows and the composer (F6).
    pub fn focus_transcript(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(transcript) = self.transcript(cx).cloned() else {
            return;
        };
        if transcript
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
        {
            self.focus_composer(window, cx);
        } else {
            transcript.update(cx, |transcript, cx| transcript.focus_rows(window, cx));
        }
    }

    /// Opens the find bar above the transcript or refocuses it with the
    /// search text selected.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transcript(cx).is_none() {
            return;
        }
        if let Some(find) = &self.find {
            find.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Find in the conversation"));
        let subscription = cx.subscribe_in(&input, window, Self::on_find_input);
        let before = window.focused(cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        self.find = Some(FindBar {
            input,
            before,
            status: FindStatus::default(),
            _input: subscription,
        });
        cx.notify();
    }

    /// Closes the find bar, removes highlights, and restores the previous
    /// focus.
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = self.find.take() else {
            return;
        };
        if let Some(transcript) = self.transcript(cx).cloned() {
            transcript.update(cx, |transcript, cx| transcript.clear_find(cx));
        }
        match find.before {
            Some(before) => before.focus(window, cx),
            None => self.focus_composer(window, cx),
        }
        cx.notify();
    }

    /// Returns whether the find bar is open and the current match
    /// position.
    pub fn find_status(&self) -> Option<FindStatus> {
        self.find.as_ref().map(|find| find.status)
    }

    /// Finds the next match (`forward`) or the previous match from
    /// anywhere in the window (F3 or Shift+F3). Opens the find bar if
    /// necessary.
    pub fn find_again(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.find_next(forward, cx);
        } else {
            self.open_find(window, cx);
        }
    }

    /// Moves to the next match down the transcript (`forward`) or the
    /// previous match.
    pub fn find_next(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(transcript) = self.transcript(cx).cloned() else {
            return;
        };
        let status = transcript.update(cx, |transcript, cx| transcript.find_next(forward, cx));
        if let Some(find) = &mut self.find {
            find.status = status;
        }
        cx.notify();
    }

    fn on_find_input(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let query = input.read(cx).value().to_string();
                let Some(transcript) = self.transcript(cx).cloned() else {
                    return;
                };
                let status = transcript.update(cx, |transcript, cx| transcript.find(&query, cx));
                if let Some(find) = &mut self.find {
                    find.status = status;
                }
                cx.notify();
            }
            InputEvent::PressEnter { shift, .. } => self.find_next(!*shift, cx),
            _ => {}
        }
    }

    /// Draws the find bar with the query, match position, previous and
    /// next buttons, and close button.
    fn render_find(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let theme = cx.theme();
        // Close sits the box's padding (p_1) and 1 px border inside its
        // right edge, and its corners follow the box's. The other buttons
        // match it.
        let button_radius = concentric_radius(theme.radius_lg, window.rem_size() * 0.25 + px(1.));
        let has_words = !find.input.read(cx).value().trim().is_empty();
        let status = find_status_text(find.status, has_words);
        let key_tip = |label: &'static str, key: &'static str| {
            move |window: &mut Window, cx: &mut App| {
                Tooltip::new(label)
                    .key_binding(Keystroke::parse(key).ok().map(Kbd::new))
                    .build(window, cx)
            }
        };
        let none = find.status.total == 0;
        Some(
            h_flex()
                .id("find-bar")
                .test_support()
                .key_context(FIND_CONTEXT)
                .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                    this.close_find(window, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &input::MoveUp, _, cx| {
                    this.find_next(false, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &input::MoveDown, _, cx| {
                    this.find_next(true, cx);
                    cx.stop_propagation();
                }))
                .w_full()
                .max_w(rems(46.))
                .px_4()
                .pt_2()
                .child(
                    h_flex()
                        .id("find-box")
                        .occlude()
                        .w_full()
                        .gap_1()
                        .p_1()
                        .rounded(theme.radius_lg)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .map(|this| match theme.control_depth() {
                            Some(depth) => depth.field(this, theme).when(
                                find.input.read(cx).focus_handle(cx).is_focused(window),
                                |this| this.focus_ring_style(window, cx),
                            ),
                            None => this.shadow_sm(),
                        })
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&find.input).small().appearance(false).prefix(
                                    Icon::new(IconName::Search)
                                        .xsmall()
                                        .text_color(theme.muted_foreground),
                                ),
                            ),
                        )
                        .child(
                            div()
                                .id("find-status")
                                .test_support()
                                .flex_none()
                                .px_1()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
                                .child(status),
                        )
                        // Open the full output at matches beyond the lines in the call
                        // details.
                        .when(find.status.in_full_output, |this| {
                            this.child(
                                Button::new("find-show-full")
                                    .ghost()
                                    .xsmall()
                                    .rounded(button_radius)
                                    .label("Show")
                                    .tooltip("Open the full output at this match")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(transcript) = this.transcript(cx).cloned() {
                                            transcript.update(cx, |transcript, cx| {
                                                transcript.show_match_in_full(window, cx)
                                            });
                                        }
                                    })),
                            )
                        })
                        .child(
                            div()
                                .id("find-previous-tip")
                                .managed_tooltip(key_tip("Previous match", "shift-enter"))
                                .child(
                                    Button::new("find-previous")
                                        .ghost()
                                        .xsmall()
                                        .rounded(button_radius)
                                        .compact()
                                        .icon(IconName::ChevronUp)
                                        .disabled(none)
                                        .accessibility_label("Previous match")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.find_next(false, cx)),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id("find-next-tip")
                                .managed_tooltip(key_tip("Next match", "enter"))
                                .child(
                                    Button::new("find-next")
                                        .ghost()
                                        .xsmall()
                                        .rounded(button_radius)
                                        .compact()
                                        .icon(IconName::ChevronDown)
                                        .disabled(none)
                                        .accessibility_label("Next match")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.find_next(true, cx)),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id("find-close-tip")
                                .managed_tooltip(key_tip("Close", "escape"))
                                .child(
                                    Button::new("find-close")
                                        .ghost()
                                        .xsmall()
                                        .rounded(button_radius)
                                        .compact()
                                        .icon(IconName::Close)
                                        .accessibility_label("Close")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_find(window, cx)
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Returns whether the user is editing a message in the composer.
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Checks whether Alt+↑ in an empty composer can edit the latest
    /// message. Requires a message, a session between turns, and no
    /// running workers.
    fn edits_last(&self, cx: &App) -> bool {
        let idle = self
            .session
            .as_ref()
            .is_some_and(|session| !session.read(cx).is_working());
        idle && self.editing.is_none()
            && self.target.is_none()
            && self.transcript(cx).is_some_and(|transcript| {
                let transcript = transcript.read(cx);
                transcript.busy_reason().is_none() && transcript.last_message().is_some()
            })
    }

    /// Loads the images in `images` that the session still stores for the
    /// composer. Also returns the number no longer available.
    fn stored_images(&self, images: &[arko::images::ImageRef], cx: &App) -> (Vec<Attached>, usize) {
        let store = self
            .session
            .as_ref()
            .and_then(|session| session.read(cx).link())
            .map(|link| link.images.clone());
        let kept: Vec<Attached> = images
            .iter()
            .filter_map(|image| {
                let stored = store.as_ref()?.get(image.id)?;
                let format = ImageFormat::from_mime_type(&stored.mime)?;
                let name = Some(stored.label.clone()).filter(|label| !label.is_empty());
                Some(Attached::new(format, stored.bytes.to_vec(), name))
            })
            .collect();
        let lost = images.len() - kept.len();
        (kept, lost)
    }

    /// Loads the user's message `item` into the composer for editing.
    /// Sending truncates the conversation just before that message and
    /// sends the new text. Esc restores the previous composer contents.
    pub fn edit_message(&mut self, item: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(transcript) = self.transcript(cx).cloned() else {
            return;
        };
        let (message, busy) = {
            let transcript = transcript.read(cx);
            if !transcript.is_editable(item) {
                return;
            }
            (transcript.message(item), transcript.busy_reason())
        };
        if let Some(busy) = busy {
            window.push_notification(format!("{busy}."), cx);
            return;
        }
        let Some((text, images)) = message else {
            return;
        };
        let (images, lost_images) = self.stored_images(&images, cx);
        match &mut self.editing {
            Some(editing) => {
                editing.item = item;
                editing.lost_images = lost_images;
            }
            None => {
                let composer = self.composer.read(cx);
                self.editing = Some(Editing {
                    item,
                    draft: composer.expanded_text(cx),
                    images: composer.images().to_vec(),
                    lost_images,
                });
            }
        }
        self.target = None;
        self.composer.update(cx, |composer, cx| {
            composer.set_text(&text, window, cx);
            composer.set_images(images, cx);
        });
        self.sync_composer(window, cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Edits a message with `text` in tests as [`Self::edit_message`]
    /// does for a message in the transcript.
    #[cfg(test)]
    pub fn edit_for_tests(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let composer = self.composer.read(cx);
        self.editing = Some(Editing {
            item: 0,
            draft: composer.expanded_text(cx),
            images: composer.images().to_vec(),
            lost_images: 0,
        });
        self.composer
            .update(cx, |composer, cx| composer.set_text(text, window, cx));
        self.sync_composer(window, cx);
        cx.notify();
    }

    /// Ends the edit and restores the previous composer contents.
    pub fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        self.composer.update(cx, |composer, cx| {
            composer.set_text(&editing.draft, window, cx);
            composer.set_images(editing.images, cx);
        });
        self.sync_composer(window, cx);
        cx.notify();
    }

    /// Sends an edited message. Unless the user disabled confirmation,
    /// asks whether to truncate the conversation or branch instead.
    fn send_edit(&mut self, outgoing: Outgoing, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.editing.as_ref().map(|editing| editing.item) else {
            return;
        };
        // A web message or worker update may have started a turn. Leave
        // the edit in the composer and explain why.
        if let Some(busy) = self
            .transcript(cx)
            .and_then(|transcript| transcript.read(cx).busy_reason())
        {
            window.push_notification(format!("{busy}."), cx);
            return;
        }
        let message = arko::Message {
            text: outgoing.text,
            images: outgoing.images.iter().map(Attached::to_arko).collect(),
            answers: Vec::new(),
            continue_uncached: false,
        };
        if !prefs::get(cx).sessions.ask_before_edit {
            self.finish_edit(Choice::Change, item, message, window, cx);
            return;
        }
        let after = self
            .transcript(cx)
            .map_or(0, |transcript| transcript.read(cx).messages_after(item));
        let agent = self.mode(cx) == Mode::Agent;
        let view = cx.entity().downgrade();
        editing::confirm(
            Change::Edit,
            after,
            agent,
            window,
            cx,
            move |choice, window, cx| {
                let message = message.clone();
                view.update(cx, |view, cx| {
                    view.finish_edit(choice, item, message, window, cx)
                })
                .ok();
            },
        );
    }

    fn finish_edit(
        &mut self,
        choice: Choice,
        item: u64,
        message: arko::Message,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let text = message.text.clone();
        match choice {
            Choice::Change => {
                let editing = session.read(cx).edit(item, message, cx);
                cx.spawn_in(window, async move |this, cx| {
                    let edited = editing.await;
                    this.update_in(cx, |this, window, cx| match edited {
                        Ok(()) => this.edited(&text, window, cx),
                        Err(why) => window.push_notification(why, cx),
                    })
                    .ok();
                })
                .detach();
            }
            Choice::Branch => {
                // End the edit only after branching succeeds. Keep it open on
                // refusal.
                self.branch(
                    session,
                    Some(item),
                    Some(message),
                    None,
                    Some(text),
                    window,
                    cx,
                );
            }
        }
    }

    /// Adds an accepted edit to the history and restores the previous
    /// composer contents.
    fn edited(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.sent(text, window, cx));
        self.end_edit(window, cx);
    }

    /// Resends the user's last message to generate a new reply. Asks
    /// whether to branch instead unless the user disabled the prompt.
    pub fn regenerate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(transcript) = self.transcript(cx).cloned() else {
            return;
        };
        let (last, busy) = {
            let transcript = transcript.read(cx);
            (transcript.last_message(), transcript.busy_reason())
        };
        if let Some(busy) = busy {
            window.push_notification(format!("{busy}."), cx);
            return;
        }
        let Some(last) = last else {
            return;
        };
        if !prefs::get(cx).sessions.ask_before_edit {
            self.finish_regenerate(Choice::Change, last, window, cx);
            return;
        }
        let after = transcript.read(cx).messages_after(last);
        let agent = self.mode(cx) == Mode::Agent;
        let view = cx.entity().downgrade();
        editing::confirm(
            Change::Regenerate,
            after,
            agent,
            window,
            cx,
            move |choice, window, cx| {
                view.update(cx, |view, cx| {
                    view.finish_regenerate(choice, last, window, cx)
                })
                .ok();
            },
        );
    }

    fn finish_regenerate(
        &mut self,
        choice: Choice,
        last: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.clone() else {
            return;
        };
        match choice {
            Choice::Change => {
                let regenerating = session.read(cx).regenerate(cx);
                cx.spawn_in(window, async move |_, cx| {
                    if let Err(why) = regenerating.await {
                        cx.update(|window, cx| window.push_notification(why, cx))
                            .ok();
                    }
                })
                .detach();
            }
            Choice::Branch => {
                // The new session sends the message again, images and all.
                let message = self
                    .transcript(cx)
                    .and_then(|transcript| transcript.read(cx).message(last));
                let first = message.map(|(text, images)| {
                    let (images, lost) = self.stored_images(&images, cx);
                    if let Some(note) = images_not_kept(lost) {
                        let them = if lost == 1 { "it" } else { "them" };
                        window.push_notification(
                            format!("{note}, so the branch sends the message without {them}."),
                            cx,
                        );
                    }
                    arko::Message {
                        text,
                        images: images.iter().map(Attached::to_arko).collect(),
                        answers: Vec::new(),
                        continue_uncached: false,
                    }
                });
                self.branch(session, Some(last), first, None, None, window, cx);
            }
        }
    }

    /// Opens a new session with the conversation up to but excluding the
    /// user's message `before`, or with the full conversation. Branching
    /// at a message puts its text in the new composer.
    pub fn branch_from(
        &mut self,
        before: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let transcript = self.transcript(cx).map(|transcript| transcript.read(cx));
        if let Some(busy) = transcript.and_then(|transcript| transcript.busy_reason()) {
            window.push_notification(format!("{busy}."), cx);
            return;
        }
        let draft = before
            .and_then(|item| transcript.and_then(|transcript| transcript.message(item)))
            .map(|(text, _)| text);
        self.branch(session, before, None, draft, None, window, cx);
    }

    /// Creates and opens a branch of `session` before message `before` or
    /// after the entire conversation. Starts it with `first` or puts
    /// `draft` in the composer. If the branch continues from edited text
    /// (`edit`), ends the edit only once branch creation succeeds.
    #[allow(clippy::too_many_arguments)]
    fn branch(
        &mut self,
        session: Entity<LiveSession>,
        before: Option<u64>,
        first: Option<arko::Message>,
        draft: Option<String>,
        edit: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let branching = session.read(cx).branch(before, cx);
        cx.spawn_in(window, async move |this, cx| {
            let branched = branching.await;
            this.update_in(cx, |this, window, cx| match branched {
                Ok(id) => {
                    if let Some(text) = &edit {
                        this.edited(text, window, cx);
                    }
                    let entry = session.read(cx).branch_entry(id);
                    cx.emit(SessionViewEvent::OpenBranch(Box::new(Branched {
                        entry,
                        first,
                        draft,
                    })));
                }
                Err(why) => window.push_notification(why, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Sends what the composer holds (the Send button).
    pub fn send_composer(&mut self, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| composer.send(cx));
    }

    /// Handles `text` as an app command, the first message in a new
    /// session, or a message, note, or answer in the open session. Clears
    /// the composer once the submission is accepted and restores the text
    /// if Arko later refuses it.
    pub fn send(&mut self, outgoing: Outgoing, window: &mut Window, cx: &mut Context<Self>) {
        self.send_as(outgoing, false, window, cx);
    }

    /// Sends `outgoing` as [`send`](Self::send) does. With
    /// `continue_uncached` the user agreed to continue the worker without
    /// its cache.
    fn send_as(
        &mut self,
        outgoing: Outgoing,
        continue_uncached: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_some() {
            self.send_edit(outgoing, window, cx);
            return;
        }
        let Outgoing { text, images } = outgoing;
        if images.is_empty() {
            match self.app_command(text.trim(), window, cx) {
                Ok(true) => {
                    self.composer
                        .update(cx, |composer, cx| composer.sent(&text, window, cx));
                    return;
                }
                Ok(false) => {}
                // Left in the composer to put right.
                Err(why) => {
                    window.push_notification(why, cx);
                    return;
                }
            }
        }
        // An open session reports its own errors. Before starting a
        // session, validate the message in the composer. Leave a rejected
        // message there for correction without starting the session.
        if self.session.is_none()
            && let Some(why) = new_session_refusal(&text, &self.composer, cx)
        {
            window.push_notification(why, cx);
            return;
        }
        // Send commands as typed even from a worker view. Arko runs them
        // or explains why it can't, just as on the web page. Send other
        // text to the worker as the terminal command `/message r1 …`.
        let command = reads_as_command(&text);
        let worker = self.session.as_ref().and(self.target.clone());
        let to_worker = worker.is_some() && !command;
        let line = match &worker {
            Some(worker) if to_worker => format!("/message {worker} {}", text.trim()),
            _ => text.clone(),
        };
        // A command runs and leaves the questions attached. Other text to
        // Arko answers them.
        let message = arko::Message {
            text: line,
            images: images.iter().map(|image| image.to_arko()).collect(),
            answers: if command || self.target.is_some() {
                Vec::new()
            } else {
                self.attached(cx)
            },
            continue_uncached,
        };
        let unsent = Unsent {
            text: text.clone(),
            images: images.clone(),
            target: worker,
            to_worker,
            answers: message.answers.clone(),
            // The composer empties once the session takes it.
            left: Left {
                text: String::new(),
                images: Vec::new(),
            },
            message: self.message_switch(cx),
        };
        let sent = match self.session.clone() {
            Some(session) => session
                .update(cx, |session, cx| {
                    session.send(arko::Input::Message(message), cx)
                })
                .map(|sent| Some((session, sent))),
            None => self.start_session(message, cx),
        };
        match sent {
            Ok(sent) => {
                self.composer
                    .update(cx, |composer, cx| composer.sent(&text, window, cx));
                self.keep_draft(Some(&Outgoing { text, images }), cx);
                self.composer_empty = true;
                // The message goes to the end, and the transcript follows it.
                if let Some(transcript) = self.transcript(cx).cloned() {
                    transcript.update(cx, |transcript, cx| transcript.scroll_to_end(cx));
                }
                if let Some((session, sent)) = sent {
                    self.follow(session, sent, Given::Message(unsent), window, cx);
                }
                cx.notify();
            }
            Err(why) => window.push_notification(why, cx),
        }
    }

    /// Tracks `sent` for a command or other input to `session` that took
    /// nothing from the window. Reports the reason for refusal only while
    /// the window still shows the same attempt.
    pub fn track(
        &mut self,
        session: Entity<LiveSession>,
        sent: Sent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow(session, sent, Given::Nothing, window, cx);
    }

    /// Waits for the result of `sent` to `session` and applies it to the
    /// [`Owner`] of the submitted window state `given`.
    fn follow(
        &mut self,
        session: Entity<LiveSession>,
        sent: Sent,
        given: Given,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Sent { attempt, verdict } = sent;
        let owner = Owner { session, attempt };
        let handle = window.window_handle();
        cx.spawn(async move |view, cx| {
            let verdict = verdict.await.ok();
            let mut given = Some(given);
            handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        if let Some(given) = given.take() {
                            view.take_verdict(owner.clone(), verdict.clone(), given, window, cx)
                        }
                    })
                })
                .ok();
            // Its window is gone. What didn't go goes back to its session
            // all the same.
            if let Some(given) = given {
                cx.update(|cx| give_back_unsent(&owner.session, given, verdict.as_ref(), cx));
            }
        })
        .detach();
    }

    /// Handles the send result for `given`. `None` means Arko stopped
    /// before reporting the outcome and the send may have succeeded. A
    /// refusal or unknown result restores what the send took.
    ///
    /// If the owner is current, shows the reason or asks for confirmation
    /// in Arko's words before retrying when required. Otherwise restores
    /// the text to its original session. A window showing another session
    /// names the intended session unless it already reported that the
    /// session failed to open.
    fn take_verdict(
        &mut self,
        owner: Owner,
        verdict: Option<arko::Verdict>,
        given: Given,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !owner.current(self, cx) {
            // What went stays gone, and nothing is asked of another attempt.
            let words: fn(&str) -> String = match verdict {
                Some(arko::Verdict::Refused(_)) => |title| {
                    format!("A message to “{title}” wasn’t sent. It’s back in its message box.")
                },
                None => |title| {
                    format!(
                        "A message to “{title}” may not have gone. It’s back in its message box, so check the transcript before you send it again."
                    )
                },
                Some(_) => return,
            };
            let session = owner.session;
            let elsewhere = self.send_home(&session, given, window, cx);
            if elsewhere && !session.read(cx).never_opened(owner.attempt) {
                let title = session.read(cx).title().clone();
                let note = crate::notify::session_note(
                    &session,
                    gpui_kit::component::notification::NotificationType::Warning,
                    words(&title),
                    cx,
                );
                window.push_notification(note, cx);
            }
            return;
        }
        let refusal = match verdict {
            Some(arko::Verdict::Accepted { partial, .. }) => {
                if let Given::Message(Unsent {
                    target: Some(worker),
                    to_worker: true,
                    ..
                }) = given
                {
                    cx.emit(SessionViewEvent::SentToWorker(worker));
                }
                if let Some(words) = partial.and_then(|partial| partial.words) {
                    window.push_notification(words, cx);
                }
                return;
            }
            Some(arko::Verdict::Refused(refusal)) => refusal,
            Some(_) => return,
            None => {
                self.give_back(given, window, cx);
                window.push_notification(crate::live::NO_VERDICT, cx);
                return;
            }
        };
        let back = self.give_back(given, window, cx);
        match (&refusal.kind, refusal.confirm, back) {
            (
                arko::RefusalKind::Uncached { worker },
                Some(arko::Confirm::ContinueUncached),
                Some(outgoing),
            ) => self.ask_continue(&owner, worker, &refusal.words, outgoing, window, cx),
            // The strip above the composer says so.
            (arko::RefusalKind::Reporting, ..) if self.is_reporting(cx) => {}
            _ => window.push_notification(refusal.words, cx),
        }
    }

    /// Restores message text to the composer, answers to the panel, and
    /// checkbox states to the tray for questions and requests that are
    /// open again. Returns the restored message.
    fn give_back(
        &mut self,
        given: Given,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Outgoing> {
        match given {
            Given::Message(unsent) => self.restore_unsent(unsent, window, cx),
            Given::Answers(answers) => {
                let open = self.session.as_ref().is_some_and(|session| {
                    let open = session.read(cx).open_questions();
                    answers
                        .answers
                        .iter()
                        .any(|given| open.iter().any(|question| question.id == given.id))
                });
                if open {
                    self.open_panel(None, window, cx);
                    if let Some(panel) = self.panel().cloned() {
                        panel.update(cx, |panel, cx| panel.refill(&answers, window, cx));
                    }
                }
                None
            }
            Given::Approvals { selection, words } => {
                // The tray is back with the requests open again.
                self.sync_approvals(window, cx);
                if let Some(tray) = self.approval_tray(cx).cloned() {
                    tray.update(cx, |tray, cx| tray.select(&selection, cx));
                }
                if let Some(words) = words {
                    self.restore_unsent(words, window, cx);
                }
                None
            }
            Given::Nothing => None,
        }
    }

    /// Restores the text and images of a failed or unconfirmed send to
    /// `session`. Appends them to the current draft and updates every
    /// window displaying the session. During an edit this updates the
    /// draft the composer will restore when the edit ends. Sessions
    /// without an ID use the new session draft. Returns whether the
    /// restored message is out of view in this window.
    fn send_home(
        &mut self,
        session: &Entity<LiveSession>,
        given: Given,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Unsent { text, images, .. }) = given.into_message() else {
            return false;
        };
        let back = Outgoing { text, images };
        let key = draft_of(session, cx);
        give_back(&key, &back, Some(cx.entity_id()), cx);
        let shown = self.draft_key(cx).as_deref() == Some(key.as_str());
        if shown {
            self.take_back(&back, window, cx);
        }
        !shown
    }

    /// Shows Arko's `warning` before `outgoing` continues a finished
    /// `worker` with an expired or unknown prompt cache. The message
    /// stays in the composer. Continue sends it only if the refused
    /// send's `owner` is current, the composer holds the same message for
    /// the same worker and recording is off. A different message or
    /// opening attempt needs its own confirmation.
    fn ask_continue(
        &mut self,
        owner: &Owner,
        worker: &str,
        warning: &str,
        outgoing: Outgoing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = owner.clone();
        let target = self.target.clone();
        let view = cx.entity().downgrade();
        crate::prompts::confirm_continue(worker, warning, window, cx, move |window, cx| {
            view.update(cx, |view, cx| {
                let holds = owner.current(view, cx)
                    && view.target == target
                    && view.editing.is_none()
                    && view
                        .composer
                        .read(cx)
                        .to_send(cx)
                        .is_some_and(|draft| draft.text == outgoing.text);
                if holds {
                    view.send_as(outgoing.clone(), true, window, cx);
                }
            })
            .ok();
        });
    }

    /// Whether the shown session's old model writes its report for a switch.
    fn is_reporting(&self, cx: &App) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.read(cx).is_reporting())
    }

    /// Restores `unsent` with its recipient and questions and returns the
    /// restored message. This requires an unchanged composer since
    /// sending and no edit in progress. Otherwise append the returned
    /// text after any new text and return `None`. In either case the
    /// session's draft and other windows receive the returned text too.
    fn restore_unsent(
        &mut self,
        unsent: Unsent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Outgoing> {
        if self.editing.is_some() || !unsent.left.holds(self.composer.read(cx), cx) {
            if let Some(session) = self.session.clone() {
                self.send_home(&session, Given::Message(unsent), window, cx);
            }
            return None;
        }
        let Unsent {
            text,
            images,
            target,
            answers,
            message,
            ..
        } = unsent;
        self.set_target(target, window, cx);
        if let Some(session) = &self.session {
            session.update(cx, |session, cx| session.reattach_questions(&answers, cx));
        }
        let back = Outgoing { text, images };
        if let Some(key) = self.draft_key(cx) {
            give_back(&key, &back, Some(cx.entity_id()), cx);
        }
        self.take_back(&back, window, cx);
        // Include message is as it was for the words, unless a request came
        // since they went.
        if let (Some(previous), Some(session)) = (message, self.session.clone()) {
            let has_text = self.composer_has_text(cx);
            session.update(cx, |session, cx| {
                session.message_restored(&previous, has_text, cx)
            });
        }
        cx.notify();
        Some(back)
    }

    /// Runs Arko command `name` as if typed. Runs it immediately if a
    /// session is open and the command takes no arguments. Otherwise
    /// leaves it in the composer for arguments or the new session's first
    /// message.
    pub fn run_slash(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let takes_words = arko::commands::find(&format!("{name} x")).is_some();
        if self.session.is_some() && !takes_words {
            self.send(
                Outgoing {
                    text: name.to_string(),
                    images: Vec::new(),
                },
                window,
                cx,
            );
            return;
        }
        let text = if takes_words {
            format!("{name} ")
        } else {
            name.to_string()
        };
        self.composer.update(cx, |composer, cx| {
            composer.set_text(&text, window, cx);
            composer.show_menu(cx);
        });
        self.focus_composer(window, cx);
    }

    /// Runs the commands the app handles itself, `false` for the others,
    /// and says why when one can't run.
    fn app_command(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        let mut words = text.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            (Some("/view"), Some(view), None) => {
                let view = match view {
                    "full" => prefs::TranscriptView::Full,
                    "quiet" => prefs::TranscriptView::Quiet,
                    "messages" => prefs::TranscriptView::Messages,
                    _ => return Ok(false),
                };
                prefs::update(cx, |prefs| prefs.view = view);
                Ok(true)
            }
            (Some("/settings"), None, None) => {
                window.dispatch_action(Box::new(menus::OpenSettings), cx);
                Ok(true)
            }
            // Before starting a session, accept a listed model name or alias,
            // or any OpenRouter slug. Defer validation until the model list is
            // available.
            (Some("/model"), Some(model), effort)
                if self.session.is_none() && model != "worker" =>
            {
                let listed = self.models.shown().map(|choices| choices.resolve(model));
                let name = match listed {
                    Some(Some((_, Some(needs)))) => {
                        return Err(format!(
                            "{model} needs {needs}. Open Settings › Models & accounts."
                        ));
                    }
                    Some(Some((name, None))) => name,
                    Some(None) if crate::openrouter::slug(model).is_none() => {
                        return Err(format!("Arko has no model called “{model}”."));
                    }
                    _ => model.to_string(),
                };
                self.set_draft_model(name, effort.map(str::to_string), cx);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Starts the new session with `message` as its first.
    fn start_session(
        &mut self,
        message: arko::Message,
        cx: &mut Context<Self>,
    ) -> Result<Option<(Entity<LiveSession>, Sent)>, String> {
        let folder = match self.draft.mode {
            Mode::Agent => Some(
                self.draft_folder()
                    .ok_or("Choose a folder for the agent to work in first.")?,
            ),
            Mode::Chat => None,
        };
        let new = NewSession {
            mode: self.draft.mode,
            folder,
            model: self.draft.model.clone(),
            // What the model list shows is what runs.
            effort: self
                .draft_model(cx)
                .and_then(|model| self.effort_for(&model, cx))
                .map(|(effort, _)| effort),
        };
        remember_mode(new.mode, cx);
        // Sample sessions don't run. Failed starts report a reason. If the
        // session can't open, restore the first message that the failed
        // attempt took from the new session's composer.
        let (session, sent) = LiveSession::create(new, arko::Input::Message(message), cx);
        drafts::set(drafts::NEW_SESSION, &Outgoing::default(), cx);
        self.draft.model = None;
        self.draft.effort = None;
        // The next new session starts as Settings say.
        self.set_draft_mode(default_mode(cx), cx);
        // The session just started may change its model's last effort.
        self.last_efforts.values_mut().for_each(Loaded::mark_stale);
        cx.emit(SessionViewEvent::Created(session.clone()));
        Ok(sent.ok().map(|sent| (session, sent)))
    }

    /// Stops the turn that runs (Esc, Stop, Mod+.).
    pub fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        if !session.read(cx).is_working() {
            return;
        }
        if let Err(why) = session.update(cx, |session, cx| session.send(arko::Input::Interrupt, cx))
        {
            window.push_notification(why, cx);
        }
    }

    /// Moves an eligible long-running call by the main agent to the
    /// background (Ctrl+B). Examples include shell commands and MCP tool
    /// calls.
    pub fn move_to_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let running = session
            .read(cx)
            .reading()
            .commands
            .iter()
            .any(|agent| agent == arko::remote::MAIN_AGENT);
        if !running {
            window.push_notification("Nothing is running that can move to the background.", cx);
            return;
        }
        let input = arko::Input::Background(arko::remote::MAIN_AGENT.to_string());
        match session.update(cx, |session, cx| session.send(input, cx)) {
            Ok(sent) => self.track(session.clone(), sent, window, cx),
            Err(why) => window.push_notification(why, cx),
        }
    }

    /// Attaches images to the message. For other files in an agent
    /// session, inserts their paths in the text.
    fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.mode(cx) == Mode::Agent;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: agent,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        let composer = self.composer.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                composer
                    .update_in(cx, |composer, window, cx| {
                        composer.attach_paths(paths, window, cx);
                        composer.focus(window, cx);
                    })
                    .ok();
            }
        })
        .detach();
    }

    /// Formats the chip with mode, model, and effort when available
    /// ("Agent · Opus 5.5 · high"). Narrow windows show only the model if
    /// known.
    pub fn chip_label(&self, cx: &App) -> String {
        let mode = self.mode(cx).label();
        let (model, effort) = match &self.session {
            Some(session) => {
                let session = session.read(cx);
                let (_, effort) = crate::live::conversation_model(&session.reading().models);
                (
                    Some(session.model().to_string()).filter(|model| !model.is_empty()),
                    effort.map(str::to_string),
                )
            }
            None => (
                self.draft_model(cx)
                    .map(|model| arko::models::display_name(&model)),
                self.draft_effort(cx),
            ),
        };
        match (model, self.width) {
            (Some(model), WidthClass::Narrow) => model,
            (Some(model), _) => {
                let mut label = format!("{mode} · {model}");
                if let Some(effort) = effort {
                    label.push_str(&format!(" · {effort}"));
                }
                label
            }
            (None, _) => mode.to_string(),
        }
    }

    /// Draws the chip popover with the mode (Chat or Agent), models
    /// grouped by access method, and effort for the chosen model.
    fn render_mode_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let opening = view.clone();
        Popover::new("mode-popover")
            .anchor(Anchor::BottomLeft)
            .on_open_change(move |open, _, cx| {
                if *open {
                    opening
                        .update(cx, |view, cx| {
                            // It opens on the main agent's models.
                            view.lists_worker_models = false;
                            view.forget_last_efforts(cx)
                        })
                        .ok();
                }
            })
            .trigger(
                Button::new("mode-model")
                    .ghost()
                    .small()
                    .label(self.chip_label(cx))
                    .dropdown_caret(true),
            )
            .content(move |_, window, cx| {
                let popover = cx.entity();
                let Some(view) = view.upgrade() else {
                    return div().into_any_element();
                };
                view.update(cx, |view, cx| view.render_mode_popover(popover, window, cx))
                    .into_any_element()
            })
            .into_any_element()
    }

    fn render_mode_popover(
        &mut self,
        popover: Entity<gpui_kit::component::popover::PopoverState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let started = self
            .session
            .as_ref()
            .is_some_and(|session| session.read(cx).has_started());
        let view = cx.entity().downgrade();
        let filter = self.model_filter.read(cx).value().to_lowercase();

        // Use the model list for a new session or the status of the open
        // session. Once a conversation starts, the picker can change the
        // model for new workers or for the main agent. Changing the main
        // agent's model starts a new conversation.
        let session_models = self
            .session
            .as_ref()
            .map(|session| session.read(cx).reading().models.clone());
        if let Some(models) = &session_models {
            self.see_session_models(models, cx);
        }
        let lists_both = started
            && session_models
                .as_ref()
                .is_some_and(|models| models.has_workers);
        let workers_only = lists_both && self.lists_worker_models;
        let (choices, current, current_effort) = match &session_models {
            None => (
                self.models.shown().cloned().unwrap_or_default(),
                self.draft_model(cx),
                None,
            ),
            Some(models) => {
                let choices = self.session_models.shown().cloned().unwrap_or_default();
                let (current, effort) = if workers_only {
                    (models.workers.as_str(), None)
                } else if started {
                    crate::live::conversation_model(models)
                } else {
                    (models.main.as_str(), Some(models.main_effort.as_str()))
                };
                (
                    choices,
                    Some(current.to_string()).filter(|model| !model.is_empty()),
                    effort.map(str::to_string),
                )
            }
        };
        // The row of the current model, also when it names its OpenAI way
        // differently.
        let selected = current.as_deref().map(|name| {
            choices
                .listed(name)
                .map_or(name, |(_, model)| model.name.as_str())
        });
        // A switch waits for the turn to end.
        let working = self
            .session
            .as_ref()
            .is_some_and(|session| session.read(cx).is_working());
        let waits = started && !workers_only && working;

        self.see_openrouter(cx);
        let rows = choices
            .groups
            .iter()
            .enumerate()
            .filter_map(|(group_ix, group)| {
                let openrouter = crate::openrouter::is_group(group);
                let models: Vec<_> = group
                    .models
                    .iter()
                    .filter(|model| {
                        // By the name its row shows too, OpenRouter's own
                        // for its models.
                        let shown = openrouter
                            .then(|| self.openrouter_model(&model.name))
                            .flatten()
                            .map(|known| known.label.to_lowercase());
                        filter.is_empty()
                            || model.name.to_lowercase().contains(&filter)
                            || model.alias.to_lowercase().contains(&filter)
                            || arko::models::display_name(&model.name)
                                .to_lowercase()
                                .contains(&filter)
                            || shown.is_some_and(|shown| shown.contains(&filter))
                    })
                    .cloned()
                    .collect();
                // Search OpenRouter's catalog too. Add the first few new matches
                // to its group without duplicating existing rows.
                let (found, unlisted, matching) = if openrouter && !filter.trim().is_empty() {
                    let catalog = &self.openrouter.catalog.models;
                    let matching = crate::openrouter::search(catalog, &filter);
                    let unlisted: Vec<_> = matching
                        .iter()
                        .map(|at| &catalog[*at])
                        .filter(|model| !models.iter().any(|row| row.name == model.name))
                        .collect();
                    let found: Vec<_> = unlisted
                        .iter()
                        .take(OPENROUTER_FOUND)
                        .map(|model| (*model).clone())
                        .collect();
                    (found, unlisted.len(), matching.len())
                } else {
                    (Vec::new(), 0, 0)
                };
                let loading = openrouter
                    && !filter.trim().is_empty()
                    && self.reading_openrouter.is_some()
                    && self.openrouter.catalog.models.is_empty();
                if models.is_empty() && found.is_empty() && !loading {
                    return None;
                }
                let usable = group.needs.is_none();
                let needs = group.needs.clone();
                // A group that can't be used is dimmed. Its rows say why in
                // their tooltips.
                let why = needs.as_ref().map(|needs| format!("Needs {needs}"));
                let muted = theme.muted_foreground;
                // The heading's and billing's colour.
                let secondary = if usable {
                    muted
                } else {
                    crate::model_select::dimmed(&theme)
                };
                // Open the OpenRouter catalog at `query` for the agent this list
                // targets.
                let browse = {
                    let (view, popover, needs) = (view.clone(), popover.clone(), needs.clone());
                    let current = current.clone();
                    move |query: String, window: &mut Window, cx: &mut App| {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        let view = view.clone();
                        crate::openrouter::browse(
                            crate::openrouter::Browse {
                                query,
                                current: current.clone(),
                                needs: needs.clone(),
                                refuse_unusable: true,
                            },
                            Rc::new(move |model, window, cx| {
                                view.update(cx, |view, cx| {
                                    view.choose_model(model.name, workers_only, window, cx)
                                })
                                .ok();
                            }),
                            window,
                            cx,
                        );
                    }
                };
                let heading = h_flex()
                    .pt_1()
                    .justify_between()
                    .text_xs()
                    .text_color(secondary)
                    .child(group.name.clone())
                    .when(openrouter, |this| {
                        let tooltip = match &self.openrouter.summary {
                            Some(summary) => format!("OpenRouter settings\n{summary}"),
                            None => "OpenRouter settings".to_string(),
                        };
                        let (view, popover) = (view.clone(), popover.clone());
                        this.child(
                            Button::new(("model-group-settings", group_ix))
                                .ghost()
                                .xsmall()
                                .compact()
                                .icon(IconName::Settings)
                                .tooltip(tooltip)
                                .accessibility_label("OpenRouter settings")
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                                    view.update(cx, |_, cx| {
                                        cx.emit(SessionViewEvent::OpenAccounts(Some(
                                            crate::settings_page::OPENROUTER_SETTINGS,
                                        )))
                                    })
                                    .ok();
                                }),
                        )
                    });
                // A row that looks further, muted, and what a screen reader
                // says for it.
                let link = |id: SharedString, text: String, spoken: String| {
                    Button::new(id)
                        .ghost()
                        .shadow_none()
                        .small()
                        .w_full()
                        .justify_start()
                        .accessibility_label(spoken)
                        .child(div().text_xs().text_color(secondary).child(text))
                };
                Some(
                    v_flex()
                        .gap_0p5()
                        .child(heading)
                        .children(models.into_iter().enumerate().map(|(ix, model)| {
                            let checked = selected == Some(model.name.as_str());
                            // Use OpenRouter's model name and show context and prices in its
                            // tooltip.
                            let known = openrouter
                                .then(|| self.openrouter_model(&model.name))
                                .flatten();
                            let label = known
                                .map(|known| known.label.clone())
                                .unwrap_or_else(|| arko::models::display_name(&model.name));
                            let details = known
                                .map(|known| known.details())
                                .filter(|details| !details.is_empty());
                            // Show per-token billing at the end of the row to match the
                            // terminal picker and Settings.
                            let billing = choices.billing(&model.name);
                            // Append the tooltip text to the screen reader label used in
                            // Settings.
                            let spoken = crate::model_select::spoken_row(
                                &label,
                                &group.name,
                                billing.as_deref(),
                                needs.as_deref(),
                            );
                            // The (i) after the name marks a tooltip with details to check
                            // before choosing the model.
                            let note = arko::models::note(&model.name);
                            let tooltip = [why.as_deref(), note.or(details.as_deref())]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join("\n");
                            let name = model.name.clone();
                            let view = view.clone();
                            let popover = popover.clone();
                            Button::new(SharedString::from(format!("model-{group_ix}-{ix}")))
                                .ghost()
                                .shadow_none()
                                .small()
                                .w_full()
                                .justify_start()
                                .disabled(!usable || waits)
                                .when(checked, |this| this.icon(IconName::Check))
                                .accessibility_label(match (note, &details) {
                                    (Some(note), _) => format!("{spoken}. {note}"),
                                    (None, Some(details)) => format!("{spoken}. {details}"),
                                    (None, None) => spoken,
                                })
                                .when(!tooltip.is_empty(), |this| this.tooltip(tooltip))
                                .when_some(note, |this, _| {
                                    this.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "model-note-{group_ix}-{ix}"
                                            )))
                                            .test_support()
                                            .flex()
                                            .child(
                                                Icon::new(IconName::Info)
                                                    .xsmall()
                                                    .text_color(secondary),
                                            ),
                                    )
                                })
                                .when_some(billing, |this, billing| {
                                    this.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "model-billing-{group_ix}-{ix}"
                                            )))
                                            .test_support()
                                            .flex_none()
                                            .pl_1()
                                            .text_xs()
                                            .text_color(secondary)
                                            .child(billing),
                                    )
                                })
                                .label(label)
                                .on_click(move |_, window, cx| {
                                    let name = name.clone();
                                    // Keep the list open for effort selection when the model offers
                                    // it. After the session starts, the switch dialog asks for effort
                                    // instead.
                                    let stays = !started && reasons(&name);
                                    // Closed first, so a dialog that asks
                                    // gives the keyboard back to the chip.
                                    if !stays {
                                        popover
                                            .update(cx, |popover, cx| popover.dismiss(window, cx));
                                    }
                                    view.update(cx, |view, cx| {
                                        view.choose_model(name, workers_only, window, cx)
                                    })
                                    .ok();
                                })
                        }))
                        .children(found.into_iter().enumerate().map(|(ix, model)| {
                            let checked = current.as_deref() == Some(model.name.as_str());
                            let details = model.details();
                            // Billed and heard as the group's own rows are.
                            let billing = choices.billing(&model.name);
                            let spoken = crate::model_select::spoken_row(
                                &model.label,
                                &group.name,
                                billing.as_deref(),
                                needs.as_deref(),
                            );
                            let tooltip = [why.as_deref(), Some(details.as_str())]
                                .into_iter()
                                .flatten()
                                .filter(|line| !line.is_empty())
                                .collect::<Vec<_>>()
                                .join("\n");
                            let (view, popover) = (view.clone(), popover.clone());
                            Button::new(SharedString::from(format!("model-found-{ix}")))
                                .ghost()
                                .shadow_none()
                                .small()
                                .w_full()
                                .justify_start()
                                .disabled(!usable || waits)
                                .when(checked, |this| this.icon(IconName::Check))
                                .accessibility_label(if details.is_empty() {
                                    spoken
                                } else {
                                    format!("{spoken}. {details}")
                                })
                                .when(!tooltip.is_empty(), |this| this.tooltip(tooltip))
                                .when_some(billing, |this, billing| {
                                    this.child(
                                        div()
                                            .flex_none()
                                            .pl_1()
                                            .text_xs()
                                            .text_color(secondary)
                                            .child(billing),
                                    )
                                })
                                .label(model.label.clone())
                                .on_click(move |_, window, cx| {
                                    let name = model.name.clone();
                                    let stays = !started && reasons(&name);
                                    // Closed first, so a dialog that asks
                                    // gives the keyboard back to the chip.
                                    if !stays {
                                        popover
                                            .update(cx, |popover, cx| popover.dismiss(window, cx));
                                    }
                                    view.update(cx, |view, cx| {
                                        view.choose_model(name, workers_only, window, cx)
                                    })
                                    .ok();
                                })
                        }))
                        .when(loading, |this| {
                            this.child(
                                div()
                                    .id("model-found-loading")
                                    .test_support()
                                    .px_2()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Loading…"),
                            )
                        })
                        .when(openrouter && filter.trim().is_empty(), |this| {
                            let browse = browse.clone();
                            this.child(
                                link(
                                    "model-browse".into(),
                                    "All OpenRouter models…".into(),
                                    match &needs {
                                        Some(needs) => {
                                            format!("All OpenRouter models, needs {needs}")
                                        }
                                        None => "All OpenRouter models".into(),
                                    },
                                )
                                .on_click(move |_, window, cx| browse(String::new(), window, cx)),
                            )
                        })
                        .when(unlisted > OPENROUTER_FOUND, |this| {
                            let query = filter.trim().to_string();
                            this.child(
                                link(
                                    "model-see-all".into(),
                                    format!("See all {matching}"),
                                    format!("See all {matching} OpenRouter models found"),
                                )
                                .on_click(move |_, window, cx| browse(query.clone(), window, cx)),
                            )
                        })
                        .into_any_element(),
                )
            });
        let rows: Vec<AnyElement> = rows.collect();

        let effort_row = (!workers_only)
            .then(|| current.clone())
            .flatten()
            .map(|model| {
                let efforts = arko::commands::dynamic_choices(
                    &arko::remote::Reading::default(),
                    "/model",
                    &[model.as_str()],
                );
                let chosen = match &self.session {
                    None => self.effort_for(&model, cx),
                    Some(_) => current_effort
                        .clone()
                        .map(|effort| (effort, EffortFrom::Chosen)),
                };
                (model, efforts, chosen)
            })
            .filter(|(_, efforts, _)| !efforts.is_empty());

        v_flex()
            .id("mode-choice")
            .key_context(MODE_CHOICE_CONTEXT)
            .w(rems(18.))
            .max_h(rems(28.))
            .gap_2()
            .child(self.render_mode_switch(
                "mode",
                &self.mode_menu_focus,
                Rc::new({
                    let view = view.clone();
                    let popover = popover.clone();
                    move |to, window, cx| {
                        let open = view
                            .update(cx, |view, _| view.session.is_some())
                            .unwrap_or(false);
                        // An open session asks in a dialog.
                        if open {
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        }
                        view.update(cx, |view, cx| view.choose_mode(to, window, cx))
                            .ok();
                    }
                }),
                window,
                cx,
            ))
            .when(working, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(if waits {
                            "Switching modes or models waits for the turn to end."
                        } else {
                            "Switching between Chat and Agent waits for the turn to end."
                        }),
                )
            })
            .when(lists_both, |this| {
                this.child(
                    h_flex()
                        .justify_center()
                        .child(self.render_model_for(window, cx)),
                )
            })
            .child(Input::new(&self.model_filter).small().cleanable(true))
            .child(
                v_flex()
                    .id("model-list")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .when_some(effort_row, |this, (model, efforts, chosen)| {
                let view = view.clone();
                this.child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Effort"),
                        )
                        .children(efforts.into_iter().map(move |effort| {
                            // Fill the chosen effort. Outline the effort the session would
                            // otherwise use and explain why.
                            let from = chosen
                                .as_ref()
                                .filter(|(shown, _)| *shown == effort)
                                .map(|(_, from)| *from);
                            let view = view.clone();
                            let popover = popover.clone();
                            let model = model.clone();
                            Button::new(SharedString::from(format!("effort-{effort}")))
                                .xsmall()
                                // A screen reader hears which one runs, and why.
                                .accessibility_label(match from {
                                    Some(EffortFrom::Chosen) => format!("{effort}, chosen"),
                                    Some(EffortFrom::LastUsed) => format!("{effort}, last used"),
                                    Some(EffortFrom::Settings | EffortFrom::Default) => {
                                        format!("{effort}, default")
                                    }
                                    None => effort.clone(),
                                })
                                .toggled(from.is_some())
                                .map(|this| match from {
                                    Some(EffortFrom::Chosen)
                                        if theme.control_style() != ControlStyle::Standard =>
                                    {
                                        this.selected(true)
                                    }
                                    Some(EffortFrom::Chosen) => this.primary(),
                                    Some(EffortFrom::LastUsed) => {
                                        this.outline().tooltip(format!("{effort} - Last used"))
                                    }
                                    Some(EffortFrom::Settings | EffortFrom::Default) => {
                                        this.outline().tooltip(format!("{effort} - Default"))
                                    }
                                    None => this.ghost(),
                                })
                                .disabled(waits)
                                .label(effort.clone())
                                .on_click(move |_, window, cx| {
                                    let (model, effort) = (model.clone(), effort.clone());
                                    popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                                    view.update(cx, |view, cx| {
                                        view.choose_effort(model, effort, window, cx)
                                    })
                                    .ok();
                                })
                        })),
                )
            })
            .into_any_element()
    }

    /// Switches the model list between Main agent and New workers after
    /// the conversation starts. Like Chat | Agent, this is a radio group.
    /// While it has focus, ← and → change the selection.
    fn render_model_for(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workers = self.lists_worker_models;
        let focused = self.model_for_focus.is_focused(window) && window.last_input_was_keyboard();
        let view = cx.entity().downgrade();
        let choose = Rc::new(move |workers: bool, cx: &mut App| {
            view.update(cx, |view, cx| {
                view.lists_worker_models = workers;
                cx.notify();
            })
            .ok();
        });
        let segment = |value: bool, id: &'static str, label: &'static str| {
            let checked = workers == value;
            let choose = choose.clone();
            h_flex()
                .id(id)
                .test_support()
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_toggled(if checked {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .aria_selected(checked)
                .when(checked, |this| this.aria_active_descendant())
                .items_center()
                .justify_center()
                .map(|this| segmented::segment_style(this, value, checked, false, cx))
                .child(segmented::segment_label(label))
                .when(!checked, |this| {
                    this.cursor_pointer()
                        .on_click(move |_, _, cx| choose(value, cx))
                })
        };
        h_flex()
            .id("model-for")
            .test_support()
            .track_focus(&self.model_for_focus)
            .role(Role::RadioGroup)
            .aria_label("Agents")
            .map(|this| segmented::track_style(this, cx))
            .on_key_down({
                let choose = choose.clone();
                move |event: &KeyDownEvent, _, cx| {
                    let to = match event.keystroke.key.as_str() {
                        "left" => false,
                        "right" => true,
                        _ => return,
                    };
                    cx.stop_propagation();
                    if to != workers {
                        choose(to, cx);
                    }
                }
            })
            .when(focused, |this| this.focus_ring_style(window, cx))
            .child(segment(false, "model-for-main", "Main agent"))
            .child(segment(true, "model-for-workers", "New workers"))
    }

    /// Switches a new session directly between Chat and Agent. An open
    /// session can switch only between turns. By default Studio explains
    /// the change and its cost and asks for confirmation. Switching to
    /// Agent also asks for a folder.
    pub fn choose_mode(&mut self, to: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            self.set_draft_mode(to, cx);
            return;
        };
        if session.read(cx).mode() == to {
            return;
        }
        if session.read(cx).is_working() {
            window.push_notification("Wait for the turn to end.", cx);
            return;
        }
        // Put the session's previous working folder first so the dialog
        // selects it by default. Add recent folders and home without duplicates.
        let mut folders: Vec<PathBuf> = session.read(cx).workspace().cloned().into_iter().collect();
        for folder in self.recent_folders.iter().chain(self.home.iter()) {
            if !folders.contains(folder) {
                folders.push(folder.clone());
            }
        }
        // With confirmation off, switch to Chat immediately. Agent mode
        // still needs a folder.
        let ask = prefs::get(cx).sessions.ask_before_switch;
        if !ask && to == Mode::Chat {
            self.switch_mode(session, to, None, window, cx);
            return;
        }
        let cost = if ask {
            session.read(cx).switch_cost(to, cx)
        } else {
            Task::ready(None)
        };
        let home = self.home.clone();
        cx.spawn_in(window, async move |this, cx| {
            let cost = cost.await;
            this.update_in(cx, |_, window, cx| {
                let view = cx.entity().downgrade();
                crate::prompts::confirm_switch(
                    to,
                    cost,
                    !ask,
                    folders,
                    home,
                    window,
                    cx,
                    move |folder, window, cx| {
                        let session = session.clone();
                        view.update(cx, |view, cx| {
                            view.switch_mode(session, to, folder, window, cx)
                        })
                        .ok();
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    fn switch_mode(
        &mut self,
        session: Entity<LiveSession>,
        to: Mode,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let switching = session.update(cx, |session, cx| session.switch_mode(to, folder, cx));
        cx.spawn_in(window, async move |_, cx| match switching.await {
            Ok(_) => {
                cx.update(|_, cx| remember_mode(to, cx)).ok();
            }
            Err(why) => {
                cx.update(|window, cx| window.push_notification(why, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn choose_model(
        &mut self,
        model: String,
        workers: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.clone() else {
            self.set_draft_model(model, None, cx);
            return;
        };
        if workers {
            self.run_command(session, format!("/model worker {model}"), window, cx);
        } else if session.read(cx).has_started() {
            self.switch_model(session, model, None, window, cx);
        } else {
            self.run_command(session, format!("/model {model}"), window, cx);
        }
    }

    fn choose_effort(
        &mut self,
        model: String,
        effort: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.session.clone() {
            None => self.set_draft_model(model, Some(effort), cx),
            Some(session) if session.read(cx).has_started() => {
                self.switch_model(session, model, Some(effort), window, cx)
            }
            Some(session) => {
                self.run_command(session, format!("/model {model} {effort}"), window, cx)
            }
        }
    }

    /// Moves the main agent to `model` at `effort` after the conversation
    /// starts. Arko chooses a supported effort if none is given. The
    /// switch starts a new conversation that carries over the current
    /// one. Settings control whether to ask first.
    fn switch_model(
        &mut self,
        session: Entity<LiveSession>,
        model: String,
        effort: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let models = session.read(cx).reading().models.clone();
        let (current, current_effort) = crate::live::conversation_model(&models);
        let keeps_model = model == current;
        // (An effort not known to be the conversation's may differ.)
        if keeps_model && (effort.is_none() || effort.as_deref() == current_effort) {
            return;
        }
        if session.read(cx).is_working() {
            window.push_notification("Wait for the turn to end.", cx);
            return;
        }
        if !prefs::get(cx).sessions.ask_before_switch {
            self.run_command(
                session,
                model_command(&model, effort.as_deref()),
                window,
                cx,
            );
            return;
        }
        // Start the effort selector at the current conversation's effort
        // adjusted by Arko for the new model.
        let efforts = if keeps_model {
            Vec::new()
        } else {
            arko::commands::dynamic_choices(&arko::remote::Reading::default(), "/model", &[&model])
        };
        let from = current_effort.unwrap_or(&models.main_effort);
        let effort = effort.or_else(|| fit_effort(&efforts, from));
        let label = self
            .openrouter_model(&model)
            .map(|known| known.label.clone())
            .unwrap_or_else(|| arko::models::display_name(&model));
        let command = move |effort: Option<&str>| model_command(&model, effort);
        let view = cx.entity().downgrade();
        crate::prompts::confirm_model_switch(
            crate::prompts::ModelSwitch {
                label,
                effort,
                efforts,
                keeps_model,
            },
            window,
            cx,
            move |effort, window, cx| {
                let command = command(effort.as_deref());
                let session = session.clone();
                view.update(cx, |view, cx| {
                    view.run_command(session, command, window, cx)
                })
                .ok();
            },
        );
    }

    /// Sends a command line to the session as the terminal does.
    fn run_command(
        &mut self,
        session: Entity<LiveSession>,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = arko::Input::Message(arko::Message {
            text: command,
            ..Default::default()
        });
        match session.update(cx, |session, cx| session.send(input, cx)) {
            Ok(sent) => self.track(session.clone(), sent, window, cx),
            Err(why) => window.push_notification(why, cx),
        }
    }

    /// Chat | Agent looks like the kit's segmented tabs, an outlined track
    /// with the chosen mode filled and outlined, each mode with its icon, and
    /// a line on what the chosen mode does. ←/→ switch while it has focus.
    /// `on_pick` hears the mode chosen. An open session switches between
    /// turns only.
    fn render_mode_switch(
        &self,
        prefix: &'static str,
        focus: &FocusHandle,
        on_pick: PickMode,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let mode = self.mode(cx);
        let (can_switch, started) = match &self.session {
            None => (true, false),
            Some(session) => {
                let session = session.read(cx);
                (
                    *session.phase() == Phase::Open && !session.is_working(),
                    session.has_started(),
                )
            }
        };
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        let segment = |value: Mode, label: &'static str, icon: gpui_kit::assets::IconName| {
            let checked = mode == value;
            let on_pick = on_pick.clone();
            h_flex()
                .id(SharedString::from(format!(
                    "{prefix}-{}",
                    label.to_lowercase()
                )))
                .test_support()
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_toggled(if checked {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .aria_selected(checked)
                .when(checked, |this| this.aria_active_descendant())
                .gap_1p5()
                .items_center()
                .justify_center()
                .map(|this| {
                    segmented::segment_style(this, value == Mode::Agent, checked, !can_switch, cx)
                })
                .child(Icon::new(icon).small())
                .child(segmented::segment_label(label))
                .when(can_switch && !checked, |this| {
                    this.cursor_pointer()
                        .on_click(move |_, window, cx| on_pick(value, window, cx))
                })
        };
        v_flex()
            .items_center()
            .gap_1()
            .child(
                h_flex()
                    .id(SharedString::from(format!("{prefix}-switch")))
                    .test_support()
                    .when(can_switch, |this| this.track_focus(focus))
                    .role(Role::RadioGroup)
                    .aria_label("Mode")
                    .map(|this| segmented::track_style(this, cx))
                    .on_key_down({
                        let on_pick = on_pick.clone();
                        move |event: &KeyDownEvent, window, cx| {
                            let to = match event.keystroke.key.as_str() {
                                "left" => Mode::Chat,
                                "right" => Mode::Agent,
                                _ => return,
                            };
                            cx.stop_propagation();
                            if can_switch && to != mode {
                                on_pick(to, window, cx);
                            }
                        }
                    })
                    .when(focused, |this| this.focus_ring_style(window, cx))
                    .child(segment(
                        Mode::Chat,
                        "Chat",
                        gpui_kit::assets::IconName::MessageSquare,
                    ))
                    .child(segment(
                        Mode::Agent,
                        "Agent",
                        gpui_kit::assets::IconName::Bot,
                    )),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{prefix}-about")))
                    .test_support()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(mode_description(mode, started)),
            )
    }

    /// The one quiet line in a new session's empty transcript, with
    /// Change… for an agent session's folder.
    fn render_draft_line(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let folder = self.draft_folder();
        let recent = self.recent_folders.clone();
        let home = self.home.clone();
        let view = cx.entity().downgrade();
        h_flex()
            .id("draft-line")
            .test_support()
            .min_w_0()
            .max_w_full()
            .gap_1()
            .text_sm()
            .text_color(theme.muted_foreground)
            .map(|this| match self.draft.mode {
                Mode::Chat => this.child("New chat"),
                Mode::Agent => this
                    .child(div().flex_none().child(match &folder {
                        Some(_) => "New agent session in",
                        None => "New agent session",
                    }))
                    .when_some(folder.clone(), |this, folder| {
                        let full_path: SharedString = folder.display().to_string().into();
                        this.child(
                            div()
                                .id("draft-folder")
                                .test_support()
                                .min_w_0()
                                .truncate()
                                .text_ellipsis_middle()
                                .text_color(theme.foreground)
                                .managed_tooltip(move |window, cx| {
                                    Tooltip::new(full_path.clone()).build(window, cx)
                                })
                                .child(shown_folder(&folder, home.as_deref())),
                        )
                    })
                    .child(
                        Button::new("change-folder")
                            .flex_none()
                            .link()
                            .small()
                            .label("Change…")
                            .dropdown_menu(move |menu, _, _| {
                                let menu = recent.iter().fold(menu, |menu, path| {
                                    let view = view.clone();
                                    let choice = path.clone();
                                    menu.item(
                                        PopupMenuItem::new(shown_folder(path, home.as_deref()))
                                            .checked(folder.as_ref() == Some(path))
                                            .on_click(move |_, _, cx| {
                                                let choice = choice.clone();
                                                view.update(cx, |view, cx| {
                                                    view.set_draft_folder(choice, cx)
                                                })
                                                .ok();
                                            }),
                                    )
                                });
                                let view = view.clone();
                                menu.when(!recent.is_empty(), |menu| menu.separator()).item(
                                    PopupMenuItem::new("Browse…").on_click(move |_, _, cx| {
                                        browse(view.clone(), cx);
                                    }),
                                )
                            }),
                    ),
            })
    }

    /// Displays the new session label or session state in place of a
    /// missing transcript.
    fn render_state(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(session) = &self.session else {
            // Choose Chat or Agent first. Agent also needs a folder.
            let view = cx.entity().downgrade();
            return v_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_3()
                .child(self.render_mode_switch(
                    "empty-mode",
                    &self.mode_focus,
                    Rc::new(move |to, window, cx| {
                        view.update(cx, |view, cx| view.choose_mode(to, window, cx))
                            .ok();
                    }),
                    window,
                    cx,
                ))
                .child(self.render_draft_line(cx))
                .into_any_element();
        };
        let session = session.read(cx);
        let text: SharedString = match session.phase() {
            Phase::Opening if session.id().is_none() => "Starting the session…".into(),
            Phase::Opening | Phase::Open | Phase::Closing => "Opening the session…".into(),
            Phase::Sample => "A sample session that shows, but doesn’t run.".into(),
            Phase::Ended => "The session has closed.".into(),
            Phase::Failed(why) => why.clone().into(),
        };
        div()
            .id("transcript-state")
            .test_support()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(text)
            .into_any_element()
    }

    /// Draws the chip for open questions that are neither attached nor in
    /// the panel. New questions received while typing show "Arko asks 2
    /// questions". Otherwise the chip shows a muted "2 open questions".
    /// Clicking opens the panel and "Not now" dismisses the questions.
    fn render_questions_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (waiting, new) = self.waiting_questions(cx);
        if waiting.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (label, color) = if new {
            (crate::questions::asks_text(&waiting), theme.foreground)
        } else {
            (
                crate::questions::open_text(waiting.len()),
                theme.muted_foreground,
            )
        };
        Some(
            h_flex()
                .id("questions-chip")
                .test_support()
                .mb_1()
                .gap_1()
                .child(
                    Button::new("questions-open")
                        .ghost()
                        .xsmall()
                        .icon(
                            Icon::new(gpui_kit::assets::IconName::MessageCircleQuestionMark)
                                .text_color(if new {
                                    theme.warning
                                } else {
                                    theme.muted_foreground
                                }),
                        )
                        .child(div().text_color(color).child(label.clone()))
                        .accessibility_label(label)
                        .tooltip_with_action("Answer", &crate::questions::AnswerQuestions, None)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.answer_questions(window, cx)),
                        ),
                )
                .child(
                    Button::new("questions-not-now")
                        .ghost()
                        .xsmall()
                        .label("Not now")
                        .tooltip("Arko goes on without your answers")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.dismiss_questions(window, cx)),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Shows which questions the next message answers ("Replying to 2
    /// questions ×") and lets the user send without answering them.
    fn render_replying(&self, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .id("questions-replying")
            .test_support()
            .flex_none()
            .h_6()
            .pl_2()
            .gap_1()
            .rounded(theme.radius)
            .bg(theme.secondary)
            .text_xs()
            .text_color(theme.secondary_foreground)
            .child(Icon::new(gpui_kit::assets::IconName::MessageCircleQuestionMark).xsmall())
            .child(crate::questions::replying_text(count))
            .child(
                Button::new("questions-detach")
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Close)
                    .tooltip("Remove")
                    .accessibility_label("Remove")
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(session) = &this.session {
                            session.update(cx, |session, cx| session.detach_questions(cx));
                        }
                        this.sync_composer(window, cx);
                    })),
            )
            .into_any_element()
    }

    /// A strip above the composer while the session waits for credentials
    /// or an approval the user put off.
    fn render_prompt(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.session.as_ref()?.read(cx);
        let text = match session.prompt()? {
            PromptKind::Credentials(credentials) => crate::prompts::need_title(&credentials.need),
            PromptKind::Mcp(_) => "The project’s MCP servers wait for your approval.".to_string(),
        };
        let theme = cx.theme();
        Some(
            h_flex()
                .id("prompt-strip")
                .test_support()
                .mb_2()
                .px_3()
                .py_2()
                .gap_2()
                .text_sm()
                .border_1()
                .border_color(theme.warning)
                .rounded(theme.radius_lg)
                .child(div().flex_1().child(text))
                .child(
                    Button::new("prompt-show")
                        .small()
                        .label("Continue…")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionViewEvent::ShowPrompt))),
                )
                .into_any_element(),
        )
    }

    /// Displays a strip above the composer while the old model writes a
    /// report for a switch. Messages to the main agent wait until it
    /// finishes.
    fn render_reporting(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.is_reporting(cx) {
            return None;
        }
        let theme = cx.theme();
        Some(
            h_flex()
                .id("reporting-strip")
                .test_support()
                .mb_2()
                .px_3()
                .py_1()
                .gap_2()
                .text_sm()
                .rounded(theme.radius_lg)
                .bg(theme.secondary)
                .text_color(theme.secondary_foreground)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child("Writing the report. Stopping skips it."),
                )
                .into_any_element(),
        )
    }

    /// The strip above the composer while it edits a message.
    fn render_editing(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lost = images_not_kept(self.editing.as_ref()?.lost_images);
        let theme = cx.theme();
        Some(
            h_flex()
                .id("editing-strip")
                .test_support()
                .mb_2()
                .px_3()
                .py_1()
                .gap_2()
                .text_sm()
                .rounded(theme.radius_lg)
                .bg(theme.secondary)
                .text_color(theme.secondary_foreground)
                .child(Icon::new(gpui_kit::assets::IconName::SquarePen).xsmall())
                .child(div().flex_1().min_w_0().truncate().child(editing_words(
                    crate::prefs::get(cx).input.keymap == crate::prefs::Keymap::Vim,
                )))
                .children(lost.map(|lost| {
                    div()
                        .id("edit-lost-images")
                        .test_support()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(lost)
                }))
                .child(
                    Button::new("cancel-edit")
                        .ghost()
                        .xsmall()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| this.end_edit(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// Shows the worker receiving composer messages ("To r1 ×") and lets
    /// the user switch back to the main agent.
    fn render_target(&self, target: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .id("composer-target")
            .test_support()
            .flex_none()
            .h_6()
            .pl_2()
            .gap_1()
            .rounded(theme.radius)
            .bg(theme.secondary)
            .text_xs()
            .text_color(theme.secondary_foreground)
            .child(Icon::new(gpui_kit::assets::IconName::Bot).xsmall())
            .child(format!("To {target}"))
            .child(
                div()
                    .id("clear-target-tip")
                    .managed_tooltip(|window, cx| {
                        Tooltip::new("Write to Arko again")
                            .key_binding(Keystroke::parse("escape").ok().map(Kbd::new))
                            .build(window, cx)
                    })
                    .child(
                        Button::new("clear-target")
                            .ghost()
                            .xsmall()
                            .compact()
                            .icon(IconName::Close)
                            .accessibility_label("Write to Arko again")
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.set_target(None, window, cx)
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_composer(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chip = self.render_mode_chip(cx);
        let target = self
            .target
            .clone()
            .map(|target| self.render_target(target, cx));
        let attached = self.attached(cx).len();
        let replying = (attached > 0).then(|| self.render_replying(attached, cx));
        let theme = cx.theme();
        let working = self
            .session
            .as_ref()
            .is_some_and(|session| session.read(cx).is_working());
        let tray = self.approval_tray(cx).cloned();
        // Above the approval tray and the composer, in the column, so the
        // transcript above gets shorter and its end stays in sight.
        let panel = self
            .answer_panel()
            .cloned()
            .map(|panel| v_flex().w_full().flex_shrink(1.).mb_2().child(panel));
        let expanded = prefs::get(cx).input.composer_expanded;
        let send_key = prefs::get(cx).input.send_key;
        let send_chord = Keystroke::parse(crate::composer::send_chord(send_key)).ok();
        let composer = v_flex()
            .id("composer")
            .test_support()
            .relative()
            .w_full()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(theme.input)
            .rounded(theme.radius_lg)
            .bg(theme.background)
            .map(|this| match theme.control_depth() {
                Some(depth) => depth.field(this, theme).when(
                    self.composer.read(cx).is_focused(window, cx),
                    |this| {
                        this.when(theme.control_style() != ControlStyle::Connected, |this| {
                            this.border_color(theme.border)
                        })
                        .focus_ring_style(window, cx)
                    },
                ),
                None => this.shadow_sm(),
            })
            .child(
                h_flex()
                    .items_start()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(self.composer.clone()))
                    .child(
                        Button::new("expand-composer")
                            .ghost()
                            .xsmall()
                            .compact()
                            .icon(Icon::new(if expanded {
                                gpui_kit::assets::IconName::Minimize2
                            } else {
                                gpui_kit::assets::IconName::Maximize2
                            }))
                            .tooltip_with_action(
                                if expanded { "Shrink" } else { "Expand" },
                                &menus::ExpandComposer,
                                None,
                            )
                            .accessibility_label(if expanded {
                                "Shrink the message box"
                            } else {
                                "Expand the message box"
                            })
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(menus::ExpandComposer), cx)
                            }),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        Button::new("attach")
                            .ghost()
                            .small()
                            .compact()
                            .icon(Icon::new(gpui_kit::assets::IconName::Paperclip))
                            .tooltip("Attach")
                            .accessibility_label("Attach")
                            .on_click(cx.listener(|this, _, window, cx| this.attach(window, cx))),
                    )
                    .child(chip)
                    .children(target)
                    .children(replying)
                    // Put the dictation button left of Send and use the space before
                    // it for words and the waveform.
                    .child(self.composer.read(cx).dictation().clone())
                    .map(|this| {
                        // Name the shortcuts in the tooltips. Esc stops the turn and the
                        // send key sends the message.
                        let (label, chord) = if working {
                            ("Stop", Keystroke::parse("escape").ok())
                        } else {
                            ("Send", send_chord.clone())
                        };
                        let button = if working {
                            Button::new("stop")
                                .primary()
                                .small()
                                .compact()
                                .icon(IconName::Square)
                                .on_click(cx.listener(|this, _, window, cx| this.stop(window, cx)))
                        } else {
                            Button::new("send")
                                .primary()
                                .small()
                                .compact()
                                .icon(IconName::ArrowUp)
                                .disabled(self.composer_empty)
                                .on_click(cx.listener(|this, _, _, cx| this.send_composer(cx)))
                        };
                        this.child(
                            div()
                                .id("send-or-stop")
                                .managed_tooltip(move |window, cx| {
                                    Tooltip::new(label)
                                        .key_binding(chord.clone().map(Kbd::new))
                                        .build(window, cx)
                                })
                                .child(button.accessibility_label(label)),
                        )
                    }),
            );
        // The tray sits just above the composer so users can include a
        // message with an answer. Reduce its maximum height under the
        // answer panel, but preserve the minimum so the scrolling column
        // measures the whole tray.
        let tallest = (window.viewport_size().height
            * if panel.is_some() {
                crate::approvals::MAX_HEIGHT_UNDER_PANEL
            } else {
                crate::approvals::MAX_HEIGHT
            })
        .max(
            tray.as_ref()
                .map_or(px(0.), |tray| tray.read(cx).least(window)),
        );
        let tray = tray.map(|tray| {
            v_flex()
                .w_full()
                .flex_shrink(1.)
                .max_h(tallest)
                .mb_2()
                .child(tray)
        });
        // A device that waits to be let in to the web page, above the tray,
        // unless the Web page popover shows it.
        let device = self
            .session
            .as_ref()
            .filter(|_| self.device_card_shows(cx))
            .map(|session| {
                div().w_full().mb_2().child(
                    crate::devices::DeviceCard::new(session)
                        .exposed(self.presented)
                        .inset(px(SHADOW_ROOM)),
                )
            });
        // Reserve room for the composer and at least TRANSCRIPT_LEAST for
        // the transcript. The panel and tray first scroll their contents
        // down to their headings and buttons. If space gets tighter,
        // scroll them together with the device card between them. This
        // keeps the buttons reachable and the composer visible.
        let stacked = panel.is_some() || device.is_some() || tray.is_some();
        let scroll = || {
            // Pad the scroll area to avoid clipping shadows. Negative margins
            // cancel the extra space.
            let room = px(SHADOW_ROOM);
            v_flex()
                .id("composer-above")
                .test_support()
                .min_h_0()
                .flex_shrink(1.)
                .overflow_y_scroll()
                .p(room)
                .m(-room)
                .children(panel)
                .children(device)
                .children(tray)
        };
        // If even hiding the transcript leaves too little room for the
        // composer and one complete row or button, scroll the composer
        // too. The user can still bring each control into view.
        if stacked && stack_room(window) < px(0.) {
            return v_flex()
                .relative()
                .w_full()
                .min_h_0()
                .child(scroll().child(composer));
        }
        v_flex()
            .relative()
            .w_full()
            .min_h_0()
            .when(stacked, |this| this.child(scroll()))
            .child(composer)
    }
}

/// Asks for a folder for the new agent session.
fn browse(view: WeakEntity<SessionView>, cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = paths.await
            && let Some(folder) = paths.into_iter().next()
        {
            view.update(cx, |view, cx| view.set_draft_folder(folder, cx))
                .ok();
        }
    })
    .detach();
}

/// Saves `mode` after a session starts or switches modes. Last used
/// applies it to the next new session.
fn remember_mode(mode: Mode, cx: &mut App) {
    let mode = match mode {
        Mode::Chat => prefs::NewSessionMode::Chat,
        Mode::Agent => prefs::NewSessionMode::Agent,
    };
    if prefs::get(cx).new_sessions.last_mode != Some(mode) {
        prefs::update(cx, |prefs| prefs.new_sessions.last_mode = Some(mode));
    }
}

/// Returns the mode in Settings › Models & accounts until the user
/// chooses one. Last used selects the previous session's mode.
fn default_mode(cx: &App) -> Mode {
    match prefs::get(cx).new_sessions.starting_mode() {
        prefs::NewSessionMode::Chat => Mode::Chat,
        _ => Mode::Agent,
    }
}

/// The command that sets the main agent's model, at `effort` if given.
fn model_command(model: &str, effort: Option<&str>) -> String {
    match effort {
        Some(effort) => format!("/model {model} {effort}"),
        None => format!("/model {model}"),
    }
}

/// Whether `model` takes an effort, so the model list offers its efforts.
fn reasons(model: &str) -> bool {
    !arko::commands::dynamic_choices(&arko::remote::Reading::default(), "/model", &[model])
        .is_empty()
}

/// Returns the main agent model from Settings for new sessions in the
/// backend's format.
fn settings_model(cx: &App) -> Option<String> {
    prefs::get(cx)
        .new_sessions
        .model
        .clone()
        .filter(|model| !model.trim().is_empty())
}

/// Returns the effort set for new sessions if Arko accepts it.
fn settings_effort(cx: &App) -> Option<String> {
    prefs::get(cx)
        .new_sessions
        .effort
        .clone()
        .filter(|effort| effort.parse::<arko::Effort>().is_ok())
}

/// Lists distinct folders from agent sessions in `sessions` in order of
/// most recent activity.
pub fn recent_folders(sessions: &[SessionEntry]) -> Vec<PathBuf> {
    let mut agents: Vec<&SessionEntry> = sessions
        .iter()
        .filter(|session| session.mode == Mode::Agent && session.workspace.is_some())
        .collect();
    agents.sort_by_key(|session| std::cmp::Reverse(session.activity()));
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in agents
        .into_iter()
        .filter_map(|session| session.workspace.clone())
    {
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders.truncate(RECENT_FOLDERS);
    folders
}

/// The user's home folder at startup.
pub struct HomeFolder(pub Option<PathBuf>);

impl Global for HomeFolder {}

/// Reads the user's home folder from the environment.
pub fn home_from_env() -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name)
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// Hears the mode picked on a Chat | Agent switch.
type PickMode = Rc<dyn Fn(Mode, &mut Window, &mut App)>;

/// Describes `mode` below the Chat | Agent switch. Includes the cost of
/// switching if the conversation has `started`.
pub fn mode_description(mode: Mode, started: bool) -> String {
    let what = match mode {
        Mode::Chat => "Chat has no tools.",
        Mode::Agent => "Agent works in a folder with tools and workers.",
    };
    if started {
        format!("{what} Switching re-reads the conversation without its cache.")
    } else {
        what.to_string()
    }
}

/// Formats `folder` with `~/…` for paths under the home folder on macOS
/// and Linux. Uses full paths on Windows.
pub fn shown_folder(folder: &Path, home: Option<&Path>) -> String {
    shown_folder_from(folder, home.filter(|_| !cfg!(windows)))
}

fn shown_folder_from(folder: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => folder.display().to_string(),
    }
}

/// Says that a part of the app comes later.
pub fn not_yet(what: &str, window: &mut Window, cx: &mut App) {
    window.push_notification(format!("{what} comes with a later version."), cx);
}

/// The minimum transcript height in rem. It keeps the latest lines
/// visible in a short window with a tall composer, answer panel, and
/// approval tray. The panel and tray shrink first.
const TRANSCRIPT_LEAST: f32 = 4.;

/// The minimum height in rem reserved above the composer for the answer
/// panel and approval tray. They scroll together in short windows. A
/// whole row or line of buttons fits with some surroundings visible.
const STACKED_LEAST: f32 = 4.;

/// The space in pixels reserved in the shared scroll area for shadows
/// extending beyond the answer panel and approval tray.
const SHADOW_ROOM: f32 = 12.;

/// The height in rem of the title and status bars plus the composer's
/// frame, buttons, and surrounding space. Excludes the transcript, panel,
/// tray, and lines of composer text.
const AROUND_THE_TEXT: f32 = 8.5;

/// Returns the window height remaining for the transcript after reserving
/// one composer line and a complete row or button for the answer panel
/// and approval tray ([`STACKED_LEAST`]). A negative value means even
/// that won't fit.
fn stack_room(window: &Window) -> Pixels {
    let rem = window.rem_size();
    // (One line of the composer's text.)
    window.viewport_size().height - rem * (STACKED_LEAST + AROUND_THE_TEXT + 1.5)
}

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let narrow = self.width == WidthClass::Narrow;
        let questions = self.render_questions_chip(cx);
        let prompt = self.render_prompt(cx);
        let editing = self.render_editing(cx);
        let reporting = self.render_reporting(cx);
        let find = self.render_find(window, cx);
        // Let the transcript fill the column so the wheel and scrollbar
        // work across its width. Center the rows inside it and redraw only
        // when the transcript changes.
        let transcript = self.transcript(cx).map(TranscriptView::cached);
        let state = transcript.is_none().then(|| self.render_state(window, cx));
        let least = self.transcript_least(window, cx);
        let theme = cx.theme();
        v_flex()
            .id("session-view")
            .test_support()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .items_center()
            .child(
                div()
                    .id("transcript")
                    .test_support()
                    .relative()
                    .flex_1()
                    .min_h(least)
                    .w_full()
                    .children(transcript)
                    .when_some(state, |this, state| {
                        this.flex()
                            .items_center()
                            .justify_center()
                            .px_4()
                            .child(state)
                    })
                    // The find bar floats over the transcript's top, so
                    // opening it moves nothing.
                    .children(find.map(|find| {
                        h_flex()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .justify_center()
                            .child(find)
                    })),
            )
            .child(
                // Center the composer column and cap it at about 46 rem. Narrow
                // windows use the full width.
                v_flex()
                    .w_full()
                    .min_h_0()
                    .when(!narrow, |this| this.max_w(rems(46.)))
                    .px_4()
                    .pb_3()
                    .children(prompt)
                    .children(questions)
                    .children(editing)
                    .children(reporting)
                    .child(self.render_composer(window, cx)),
            )
    }
}

/// Formats the search status and current match position for the find bar.
fn find_status_text(status: FindStatus, has_words: bool) -> String {
    match (status.current, status.total) {
        _ if !has_words => String::new(),
        _ if status.searching => "Searching…".to_string(),
        (_, 0) => "No matches".to_string(),
        (Some(current), total) if status.in_full_output => {
            format!("{} of {total} in the full output", current + 1)
        }
        (Some(current), total) => format!("{} of {total}", current + 1),
        // Matches, none of them on show (words that matched nothing
        // before).
        (None, total) => crate::figures::plural(total, "match", "matches"),
    }
}

/// A Markdown conversation export ready to write.
pub(crate) struct Export {
    pub text: String,
    /// It starts partway through the conversation.
    pub starts_partway: bool,
}

/// Returns the editing prompt above the composer. It explains that Esc
/// cancels the edit (in normal mode with Vim keys).
fn editing_words(vim: bool) -> &'static str {
    if vim {
        "Editing message. Esc in normal mode cancels."
    } else {
        "Editing message. Esc cancels."
    }
}

/// Formats the notification for a completed export to `path`.
fn exported_words(path: &Path, starts_partway: bool) -> String {
    let tail = if starts_partway {
        ", without the earliest messages."
    } else {
        "."
    };
    format!("Exported to {}{tail}", path.display())
}

/// Writes `export` to `path` off the UI thread and reports the result.
/// Writes to a neighboring file first and renames it to `path` so a
/// failed write leaves the original file intact.
fn write_export(export: Export, path: PathBuf, window: &mut Window, cx: &mut App) {
    let written = cx.background_spawn({
        let path = path.clone();
        async move { crate::export::write(&path, &export.text) }
    });
    let starts_partway = export.starts_partway;
    window
        .spawn(cx, async move |cx| {
            let written = written.await;
            cx.update(|window, cx| match written {
                Ok(()) => window.push_notification(exported_words(&path, starts_partway), cx),
                Err(error) => window.push_notification(
                    gpui_kit::component::notification::Notification::error(format!(
                        "Couldn’t export to {}. {}",
                        path.display(),
                        crate::export::why(&error)
                    )),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::{
        FindStatus, editing_words, exported_words, find_status_text, images_not_kept,
        mode_description, recent_folders, shown_folder_from,
    };
    use crate::backend::Backend as _;
    use crate::backend::{FakeBackend, Mode, SessionEntry};
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    #[test]
    fn the_mode_line_says_what_the_mode_does_and_what_switching_costs() {
        assert_eq!(mode_description(Mode::Chat, false), "Chat has no tools.");
        assert_eq!(
            mode_description(Mode::Agent, true),
            "Agent works in a folder with tools and workers. Switching re-reads the conversation without its cache."
        );
    }

    #[test]
    fn the_editing_strip_says_how_esc_cancels() {
        assert_eq!(editing_words(false), "Editing message. Esc cancels.");
        assert_eq!(
            editing_words(true),
            "Editing message. Esc in normal mode cancels."
        );
    }

    #[test]
    fn an_export_that_starts_partway_says_so_in_one_sentence() {
        let path = Path::new("/tmp/Notes.md");
        assert_eq!(exported_words(path, false), "Exported to /tmp/Notes.md.");
        assert_eq!(
            exported_words(path, true),
            "Exported to /tmp/Notes.md, without the earliest messages."
        );
    }

    #[test]
    fn the_find_bar_says_where_the_find_is() {
        let status = |current: Option<usize>, total: usize| FindStatus {
            current,
            total,
            ..FindStatus::default()
        };
        assert_eq!(find_status_text(status(Some(2), 12), true), "3 of 12");
        assert_eq!(find_status_text(status(None, 12), true), "12 matches");
        assert_eq!(find_status_text(status(None, 2), true), "2 matches");
        assert_eq!(find_status_text(status(None, 1), true), "1 match");
        assert_eq!(find_status_text(status(None, 0), true), "No matches");
        assert_eq!(find_status_text(status(None, 12), false), "");
    }

    #[test]
    fn an_edit_says_how_many_of_its_images_are_gone() {
        assert_eq!(images_not_kept(0), None);
        assert_eq!(
            images_not_kept(1).as_deref(),
            Some("1 image is no longer kept")
        );
        assert_eq!(
            images_not_kept(2).as_deref(),
            Some("2 images are no longer kept")
        );
        assert_eq!(
            images_not_kept(3).as_deref(),
            Some("3 images are no longer kept")
        );
    }

    #[test]
    fn recent_folders_are_agent_folders_latest_first_each_once() {
        let backend = FakeBackend::sample("/arko", SystemTime::now());
        let sessions: Vec<SessionEntry> = backend.sessions().unwrap();
        assert!(sessions.iter().any(|session| session.mode == Mode::Chat));
        assert_eq!(
            recent_folders(&sessions),
            [
                PathBuf::from("/home/ada/src/arko"),
                PathBuf::from("/home/ada/src/gpui_kit")
            ]
        );
    }

    #[test]
    fn folders_under_home_read_from_a_tilde() {
        let home = Some(Path::new("/home/ada"));
        assert_eq!(
            shown_folder_from(Path::new("/home/ada/src/arko"), home),
            "~/src/arko"
        );
        assert_eq!(shown_folder_from(Path::new("/home/ada"), home), "~");
        assert_eq!(shown_folder_from(Path::new("/srv/data"), home), "/srv/data");
        assert_eq!(
            shown_folder_from(Path::new("/home/adam"), home),
            "/home/adam"
        );
        assert_eq!(shown_folder_from(Path::new("/srv"), None), "/srv");
    }
}
