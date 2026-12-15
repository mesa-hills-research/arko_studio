//! Studio can run several sessions at once. Each runs on its own engine
//! threads regardless of which window displays it. Switching sessions in a
//! window leaves the previous session running. The sidebar shows its
//! activity.
//!
//! A [`LiveSession`] keeps the input channel, event feed, and statistics for
//! one session. Studio sends input in order with [`arko::Request::Send`].
//! The engine replies to each send with a verdict (see [`Sent`]).
//!
//! Background tasks collect activity and worker updates from the feed,
//! session status, and prompts to confirm quitting. The UI thread applies
//! these updates at most once per frame. A burst of updates becomes one
//! change without making the engine wait for the UI.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arko::approvals::{ApprovalRequest, MessageSwitch};
use arko::questions::AgentQuestion;
use arko::remote::{
    Activity, DeviceRequest, Feed, Question, Reading, Update, WorkerState, WorkerSummary,
};
use async_trait::async_trait;
use gpui_kit::*;
use tokio::sync::{Notify, mpsc, oneshot};

use crate::backend::{Launch, Mode, NewSession, SessionEntry, SessionId, SharedBackend, Start};

/// Minimum interval between UI updates from the engine (one frame).
pub const FRAME: Duration = Duration::from_millis(16);

/// The refresh interval for views that display session details. Commands
/// can change details such as the handover size for a model or worker
/// without an update to the status or feed.
pub const DETAILS_EVERY: Duration = Duration::from_secs(1);

/// Session indicators for the sidebar. Only unusual states are shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Indicator {
    /// A turn is in progress.
    pub working: bool,
    /// The agent has an unanswered question.
    pub question: bool,
    /// A request is pending in the approval tray.
    pub approval: bool,
}

/// The open sessions shared by all Studio windows.
#[derive(Default)]
pub struct LiveSessions {
    sessions: Vec<Entity<LiveSession>>,
    indicators: HashMap<SessionId, Indicator>,
    /// The latest title from each engine. The sidebar refreshes the list
    /// when a title changes, even if a model generates a title while the
    /// window displays a different session.
    titles: HashMap<SessionId, SharedString>,
}

impl Global for LiveSessions {}

impl LiveSessions {
    /// Returns the session with ID `id` if it's open in Studio.
    pub fn find(id: &SessionId, cx: &App) -> Option<Entity<LiveSession>> {
        cx.global::<Self>()
            .sessions
            .iter()
            .find(|session| session.read(cx).id.as_ref() == Some(id))
            .cloned()
    }

    /// Returns all sessions open in Studio.
    pub fn all(cx: &App) -> Vec<Entity<LiveSession>> {
        cx.global::<Self>().sessions.clone()
    }

    /// Returns the sidebar indicators for session `id`.
    pub fn indicator(id: &SessionId, cx: &App) -> Indicator {
        cx.global::<Self>()
            .indicators
            .get(id)
            .copied()
            .unwrap_or_default()
    }

    /// Returns the latest title from each open session's engine.
    pub fn titles(cx: &App) -> HashMap<SessionId, SharedString> {
        cx.global::<Self>().titles.clone()
    }

    fn set_title(id: &SessionId, title: &SharedString, cx: &mut App) {
        if cx.global::<Self>().titles.get(id) != Some(title) {
            cx.update_global::<Self, _>(|this, _| {
                this.titles.insert(id.clone(), title.clone());
            });
        }
    }

    /// Returns the IDs of sessions open in Studio.
    pub fn ids(cx: &App) -> Vec<SessionId> {
        cx.global::<Self>()
            .sessions
            .iter()
            .filter_map(|session| session.read(cx).id.clone())
            .collect()
    }

    fn add(session: Entity<LiveSession>, cx: &mut App) {
        cx.update_global::<Self, _>(|this, _| this.sessions.push(session));
    }

    /// Counts `session` as open in this app (tests).
    #[cfg(test)]
    pub fn add_for_tests(session: Entity<LiveSession>, cx: &mut App) {
        Self::add(session, cx);
    }

    /// Removes `entity` and any entries for `id` during a session update.
    fn remove(entity: EntityId, id: Option<&SessionId>, cx: &mut App) {
        cx.update_global::<Self, _>(|this, _| {
            this.sessions
                .retain(|session| session.entity_id() != entity);
            if let Some(id) = id {
                this.indicators.remove(id);
                this.titles.remove(id);
            }
        });
    }

    /// Sets the sidebar indicators for session `id` in previews and
    /// screenshots without a running session. Running sessions set their
    /// own indicators.
    #[doc(hidden)]
    pub fn set_indicator(id: &SessionId, indicator: Indicator, cx: &mut App) {
        if cx.global::<Self>().indicators.get(id) != Some(&indicator) {
            cx.update_global::<Self, _>(|this, _| {
                this.indicators.insert(id.clone(), indicator);
            });
        }
    }
}

/// The current stage of a session's lifecycle.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// The engine is opening the session. It checks credentials and sets up
    /// MCP servers and the workflow.
    Opening,
    Open,
    /// A sample session from the fake backend. Studio displays it without
    /// running it.
    Sample,
    /// The engine is stopping its work after a quit request.
    Closing,
    /// The session's engine has shut down.
    Ended,
    /// The session couldn't open. The message explains why to the user.
    Failed(String),
}

/// Studio's connection to the engine of an open session.
#[derive(Clone)]
pub struct Link {
    pub info: arko::SessionInfo,
    pub feed: Feed,
    /// The input sender keeps the session alive. The engine shuts down if
    /// the input channel closes. Studio sends input through `requests`.
    _input: mpsc::UnboundedSender<arko::Input>,
    requests: mpsc::UnboundedSender<arko::Request>,
    pub details: Arc<arko::details::Details>,
    /// Images from messages and tools indexed by their IDs in the feed.
    pub images: arko::images::Images,
    /// Session details at startup. MCP servers, skills, and indexes each get
    /// a line.
    pub banner: arko::Banner,
}

/// An event for the window displaying the session.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveEvent {
    Opened,
    /// The session failed to open. `None` means the user cancelled.
    Failed(Option<String>),
    /// The engine needs credentials or MCP approval. See
    /// [`LiveSession::prompt`].
    Prompt,
    /// A message from Arko during startup.
    Note(arko::Level, String),
    /// The engine asks whether to stop jobs and workers before quitting.
    /// See [`LiveSession::quit_ask`].
    QuitAsked,
    Ended,
    TurnEnded,
    QuestionAsked,
    /// A new request arrived in the approval tray.
    ApprovalRequested,
    /// A request to the engine failed. The message explains the failure.
    Refused(String),
    /// A worker reported, failed, or stopped with a reason. Studio
    /// suppresses this event for workers the user stopped here.
    WorkerEnded(WorkerEnd),
}

/// A request to send input to the engine now or when the session opens.
pub struct Sent {
    /// The session's attempt number when Studio sent the input (see
    /// [`LiveSession::attempt`]). The verdict applies only to that attempt.
    pub attempt: u64,
    /// The engine's verdict. If the engine stops before replying, the
    /// channel closes without a verdict. The input may still have reached
    /// the engine.
    pub verdict: oneshot::Receiver<arko::Verdict>,
}

/// Local changes awaiting the engine's verdict on a send. Studio hides
/// questions the user answered or dismissed and approval requests the user
/// answered. Acceptance settles them. Refusal reopens them and leaves the
/// named workers running.
struct Pending {
    /// The ID of the send awaiting a verdict.
    id: u64,
    questions: Vec<String>,
    approvals: Vec<String>,
    stops: Vec<String>,
}

/// A worker the user asked Studio to stop. The engine hasn't reported the
/// end of its run yet.
struct Stop {
    id: String,
    /// The time of the stop request in Unix milliseconds.
    at: i64,
    /// Whether the stop is part of closing the session. The user may still
    /// cancel the close.
    closing: bool,
}

/// How a worker's run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Reported,
    Failed,
    /// The lead or the user stopped the worker, or an error stopped it. A
    /// new message may let it resume after an expired login or a usage
    /// limit.
    Stopped,
}

/// Notification details for a worker that reported, failed, or stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkerEnd {
    /// The worker ID (for example, `r2`).
    pub id: String,
    /// The worker that started this one, or `None` if the main agent did.
    pub parent: Option<String>,
    pub how: Ended,
    /// The first nonempty line of the report or the reason the worker
    /// failed or stopped. Studio keeps the full error or reason when
    /// available but shows only the first line.
    pub detail: Option<String>,
}

impl WorkerEnd {
    /// Returns notification details if `worker` reported, failed, or stopped
    /// with a reason. A stop without a reason needs no notification.
    fn of(worker: &WorkerSummary) -> Option<Self> {
        let how = match worker.state {
            WorkerState::Finished => Ended::Reported,
            WorkerState::Failed => Ended::Failed,
            WorkerState::Stopped => Ended::Stopped,
            _ => return None,
        };
        let detail = match how {
            Ended::Reported => worker
                .report
                .as_deref()
                .and_then(|report| report.lines().find(|line| !line.trim().is_empty())),
            // Prefer the full error to the truncated `last` message.
            Ended::Failed => worker.error.as_deref().or(worker.last.as_deref()),
            Ended::Stopped => worker.error.as_deref(),
        }
        .map(str::trim)
        .filter(|detail| !detail.is_empty())
        .map(str::to_string);
        if how == Ended::Stopped && detail.is_none() {
            return None;
        }
        Some(Self {
            id: worker.id.clone(),
            parent: worker.parent.clone(),
            how,
            detail,
        })
    }
}

/// The kind of prompt the engine issues when opening a session.
pub enum PromptKind {
    /// Credentials required to open the session.
    Credentials(Credentials),
    /// Whether to start the project's MCP servers.
    Mcp(McpRequest),
}

/// The credentials required to open a session and where to supply an API
/// key if applicable.
#[derive(Debug, Clone, PartialEq)]
pub struct Credentials {
    pub need: arko::Need,
    /// Where to supply the key. `None` means a key won't work (for example,
    /// the session requires a login or a CLI).
    pub key: Option<KeyEntry>,
}

/// Where to provide an API key requested by the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEntry {
    /// The dialog saves the key in the keyring.
    Dialog,
    /// The environment Studio starts in. No keyring is available to save
    /// the key.
    Environment,
}

impl Credentials {
    /// Determines what the credentials dialog offers for `need`. If a key
    /// can meet the requirement, this checks whether the keyring was
    /// available at session startup. Other prompts skip the keyring check.
    ///
    /// Call this off the UI thread because it may wait for the keyring.
    pub fn asked(need: arko::Need, backend: &dyn crate::backend::Backend) -> Self {
        let key = crate::prompts::takes_key(&need).then(|| {
            if backend.keyring().is_some_and(|note| note.unreachable) {
                KeyEntry::Environment
            } else {
                KeyEntry::Dialog
            }
        });
        Self { need, key }
    }
}

/// A project's MCP servers waiting for the user's approval.
#[derive(Debug, Clone, PartialEq)]
pub struct McpRequest {
    /// The project's `.arko/mcp.json` or `.mcp.json` file.
    pub file: PathBuf,
    /// Each server's name and command.
    pub servers: Vec<(String, String)>,
    /// Invalid server entries and the reasons Arko skipped them. Arko
    /// checks earlier approvals and refusals before issuing a prompt.
    pub skipped: Vec<String>,
}

/// The user's answer to a [`Prompt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptAnswer {
    /// Check the credentials again.
    Again,
    /// Don't open the session.
    Cancel,
    /// `Some(true)` starts the MCP servers and `Some(false)` refuses them.
    /// Arko remembers either decision. With `None`, Arko skips the servers
    /// this time and asks again next time.
    Mcp(Option<bool>),
}

/// An identifier that keeps each answer tied to the prompt it was meant
/// for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptId(u64);

/// A question the engine is waiting for the user to answer.
pub struct Prompt {
    pub kind: PromptKind,
    reply: oneshot::Sender<PromptAnswer>,
}

/// A prompt or message sent from the engine to Studio.
enum Asked {
    Prompt(Prompt),
    Note(arko::Level, String),
}

/// The engine's end of the prompt channel. It sends prompts and messages
/// from the engine threads to Studio as the session opens.
struct AppPrompter {
    asked: mpsc::UnboundedSender<Asked>,
    backend: SharedBackend,
}

/// The error returned when cancelling a prompt prevents the session from
/// opening. The window suppresses the error message.
pub const CANCELLED: &str = "You cancelled.";

#[async_trait]
impl arko::Prompter for AppPrompter {
    async fn need_credentials(&self, need: &arko::Need) -> Result<(), String> {
        let (reply, answer) = oneshot::channel();
        let prompt = Prompt {
            kind: PromptKind::Credentials(Credentials::asked(need.clone(), &*self.backend)),
            reply,
        };
        if self.asked.send(Asked::Prompt(prompt)).is_err() {
            return Err(need.message());
        }
        match answer.await {
            Ok(PromptAnswer::Again) => Ok(()),
            _ => Err(CANCELLED.to_string()),
        }
    }

    async fn approve_project_mcp(
        &self,
        approval: &arko::McpApproval,
    ) -> Result<Option<bool>, String> {
        let (reply, answer) = oneshot::channel();
        let prompt = Prompt {
            kind: PromptKind::Mcp(McpRequest {
                file: approval.file.clone(),
                servers: approval.servers.clone(),
                skipped: approval.skipped.clone(),
            }),
            reply,
        };
        if self.asked.send(Asked::Prompt(prompt)).is_err() {
            return Ok(None);
        }
        match answer.await {
            Ok(PromptAnswer::Mcp(answer)) => Ok(answer),
            Ok(PromptAnswer::Cancel) => Err(CANCELLED.to_string()),
            _ => Ok(None),
        }
    }

    fn note(&self, level: arko::Level, text: &str) {
        let _ = self.asked.send(Asked::Note(level, text.to_string()));
    }
}

/// Engine updates collected by background tasks since the last UI update.
#[derive(Default)]
struct Drained {
    reading: Option<Arc<Reading>>,
    activity: Option<Activity>,
    workers: Vec<WorkerSummary>,
    /// Worker IDs and summaries at the end of each run. The feed reports
    /// each end once, just after the final summary. A worker may resume and
    /// send another summary in the same batch.
    ended: Vec<(String, Option<WorkerSummary>)>,
    quit_asks: Vec<arko::QuitAsk>,
}

impl Drained {
    fn is_empty(&self) -> bool {
        self.reading.is_none()
            && self.activity.is_none()
            && self.workers.is_empty()
            && self.ended.is_empty()
            && self.quit_asks.is_empty()
    }
}

/// Studio's record of how the user handled questions. The engine reports
/// open questions separately in its status.
#[derive(Default)]
struct Questions {
    /// Questions answered, dismissed, or replied to in Studio. Once the
    /// engine accepts the input, these stay hidden until the status stops
    /// listing them as open.
    settled: std::collections::HashSet<String>,
    /// Questions attached to the message box in the order asked (for
    /// example, "Replying to 2 questions").
    attached: Vec<String>,
    /// Questions the answer panel has shown.
    seen: std::collections::HashSet<String>,
    /// Questions that were open when the session opened or appeared in the
    /// status since then.
    known: std::collections::HashSet<String>,
}

impl Questions {
    /// Updates the open questions from the latest status. Returns whether
    /// any question is new.
    fn read(&mut self, open: &[AgentQuestion]) -> bool {
        let is_open = |id: &String| open.iter().any(|question| question.id == *id);
        self.settled.retain(is_open);
        self.attached.retain(is_open);
        let mut new = false;
        for question in open {
            new |= self.known.insert(question.id.clone());
        }
        new
    }

    /// Returns the IDs of questions `input` answers, dismisses, or replies
    /// to.
    fn settled_by(input: &arko::Input) -> Vec<String> {
        match input {
            arko::Input::AnswerQuestions(answers) => answers
                .answers
                .iter()
                .filter(|answer| !answer.answer.is_empty())
                .map(|answer| answer.id.clone())
                .collect(),
            arko::Input::DismissQuestions(ids) => ids.clone(),
            arko::Input::Message(message) => message.answers.clone(),
            _ => Vec::new(),
        }
    }

    /// Clears the question state so the session can reload it on reopening.
    fn reopened(&mut self) {
        *self = Self::default();
    }
}

/// Local state for devices waiting to access the session's web page. The
/// engine reports pending requests separately in its status.
#[derive(Default)]
struct Devices {
    /// The engine's pairing service for granting access.
    pairing: Option<Arc<arko::remote::Pairing>>,
    /// Requests answered in Studio until the engine drops them from its
    /// status.
    answered: Vec<u64>,
}

/// Studio's record of how the user handled requests in the approval tray.
/// The engine reports pending requests separately in its status.
#[derive(Default)]
struct Approvals {
    /// Requests answered in Studio and accepted by the engine. They stay
    /// hidden until the engine stops listing them in its status.
    answered: std::collections::HashSet<String>,
    /// Requests listed in the status since the session opened.
    known: std::collections::HashSet<String>,
}

impl Approvals {
    /// Updates the requests from the latest status. Returns whether any
    /// request is new.
    fn read(&mut self, waiting: &[ApprovalRequest]) -> bool {
        self.answered
            .retain(|id| waiting.iter().any(|request| request.id == *id));
        let mut new = false;
        for request in waiting {
            new |= self.known.insert(request.id.clone());
        }
        new
    }

    /// Returns the IDs of approval requests answered by `input`.
    fn answered_by(input: &arko::Input) -> Vec<String> {
        match input {
            arko::Input::AnswerApprovals(answers) => answers
                .choices
                .iter()
                .map(|choice| choice.id.clone())
                .collect(),
            _ => Vec::new(),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// A session open in Studio.
pub struct LiveSession {
    /// A key that identifies the session before it has an ID.
    key: u64,
    /// The session ID. `None` until the engine creates a new session.
    id: Option<SessionId>,
    title: SharedString,
    mode: Mode,
    /// The folder an agent session works in.
    workspace: Option<PathBuf>,
    /// The display name of the main agent's model.
    model: SharedString,
    phase: Phase,
    link: Option<Link>,
    reading: Arc<Reading>,
    activity: Activity,
    workers: Vec<WorkerSummary>,
    /// The number of windows displaying the session.
    shown: usize,
    /// Input and requests queued during startup. Studio sends them in order
    /// when the session opens.
    queued_requests: std::cell::RefCell<Vec<arko::Request>>,
    /// A counter that invalidates earlier Share results in all windows when
    /// the user chooses Stop or Close.
    sharing_epoch: std::cell::Cell<u64>,
    prompt: Option<(PromptId, Prompt)>,
    /// The prompt count used to assign each [`PromptId`].
    prompts: u64,
    quit_ask: Option<arko::QuitAsk>,
    /// The jobs and workers the user agreed to stop to close the session.
    quit_agreed: Option<arko::QuitAsk>,
    /// The user's responses to agent questions in Studio.
    questions: Questions,
    /// Local state for the approval tray during the current engine run.
    approvals: Approvals,
    /// Device requests for the session's web page and Studio's responses
    /// during the current engine run.
    devices: Devices,
    /// Whether Arko includes the message box text in an approval response.
    /// The switch belongs to the draft and survives a switch between Chat
    /// and Agent. It tracks the session's requests even if another window
    /// shows the session or no window does.
    message: MessageSwitch,
    /// The last time the user viewed the session or sent input, in Unix
    /// milliseconds. Cache reminders stop after an hour of inactivity.
    touched_at: i64,
    /// A counter for detecting stale reads of the conversation. Studio
    /// increments it for new input, edits, and resends.
    input_epoch: std::cell::Cell<u64>,
    /// The number of times the session opened. Each opening has a new feed.
    opened: u64,
    /// The number of attempts to start or reopen the session. Input belongs
    /// to the attempt active when it was sent. That attempt expires on
    /// failure, shutdown, or the next attempt.
    attempt: u64,
    /// Local changes awaiting a verdict on the corresponding input.
    pending: Vec<Pending>,
    /// Workers the user asked Studio to stop. Each stays here until the end
    /// of its run. A stop after the request needs no notification.
    stops: Vec<Stop>,
    /// The send count used to distinguish [`Pending`] entries.
    sends: u64,
    /// Whether the current or next turn is a short message to refresh the
    /// cache.
    refresh_coming: bool,
    /// Whether the current turn is a cache refresh message.
    refresh_running: bool,
    /// Whether the last completed turn was a cache refresh.
    refreshed_last: bool,
    /// Number of batches of engine updates applied during a test.
    #[cfg(test)]
    applied: usize,
    /// The test response to a cache refresh request.
    #[cfg(test)]
    refresh_answer: Option<Result<arko::Refreshed, String>>,
    /// A test feed for a session that hasn't opened.
    #[cfg(test)]
    followed: Option<Feed>,
    _tasks: Vec<Task<()>>,
    /// Background tasks that drain the current feed. They stop when Studio
    /// drops the feed.
    _feed: Vec<Task<()>>,
    _rename: Option<Task<()>>,
}

impl EventEmitter<LiveEvent> for LiveSession {}

impl LiveSession {
    fn blank(cx: &mut App) -> Self {
        static KEYS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let _ = cx;
        Self {
            key: KEYS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            id: None,
            title: "New session".into(),
            mode: Mode::Agent,
            workspace: None,
            model: SharedString::default(),
            phase: Phase::Opening,
            link: None,
            reading: Arc::default(),
            activity: Activity::default(),
            workers: Vec::new(),
            shown: 0,
            queued_requests: Default::default(),
            sharing_epoch: Default::default(),
            prompt: None,
            prompts: 0,
            quit_ask: None,
            quit_agreed: None,
            questions: Questions::default(),
            approvals: Approvals::default(),
            devices: Devices::default(),
            message: MessageSwitch::default(),
            touched_at: crate::figures::now_ms(),
            input_epoch: std::cell::Cell::new(0),
            opened: 0,
            attempt: 0,
            pending: Vec::new(),
            stops: Vec::new(),
            sends: 0,
            refresh_coming: false,
            refresh_running: false,
            refreshed_last: false,
            #[cfg(test)]
            applied: 0,
            #[cfg(test)]
            refresh_answer: None,
            #[cfg(test)]
            followed: None,
            _tasks: Vec::new(),
            _feed: Vec::new(),
            _rename: None,
        }
    }

    /// Opens the saved session `entry` in Studio.
    pub fn resume(entry: &SessionEntry, cx: &mut App) -> Entity<Self> {
        let mut this = Self::blank(cx);
        this.set_entry(entry);
        Self::start(this, Start::Resume(entry.id.clone()), cx)
    }

    /// Creates a session and queues `first` until it opens. Returns the
    /// session and either a handle to the send or an error if the session
    /// can't accept it.
    pub fn create(
        new: NewSession,
        first: arko::Input,
        cx: &mut App,
    ) -> (Entity<Self>, Result<Sent, String>) {
        let mut this = Self::blank(cx);
        this.mode = new.mode;
        this.workspace = new.folder.clone().filter(|_| new.mode == Mode::Agent);
        this.model = new
            .model
            .as_deref()
            .map(arko::models::display_name)
            .unwrap_or_default()
            .into();
        this.title = match &first {
            arko::Input::Message(message) => first_line(&message.text),
            _ => "New session".into(),
        };
        let session = Self::start(this, Start::New(new), cx);
        let sent = session.update(cx, |session, cx| session.send(first, cx));
        (session, sent)
    }

    fn start(this: Self, start: Start, cx: &mut App) -> Entity<Self> {
        let session = cx.new(|cx| {
            let mut this = this;
            this.launch(start, cx);
            this
        });
        // A session the backend refused to start won't run or produce later
        // notifications.
        let runs = !matches!(session.read(cx).phase, Phase::Failed(_));
        if runs {
            LiveSessions::add(session.clone(), cx);
        }
        session.update(cx, |session, cx| session.update_indicator(cx));
        // Notify the user about turns, questions, and cache expiry even
        // while they're away from the session.
        if runs {
            crate::notify::watch(&session, cx);
            crate::cache_reminders::watch(&session, cx);
        }
        session
    }

    fn set_entry(&mut self, entry: &SessionEntry) {
        self.id = Some(entry.id.clone());
        self.title = entry.title.clone().into();
        self.mode = entry.mode;
        self.workspace = entry.workspace.clone();
        self.model = arko::models::display_name(&entry.model).into();
    }

    fn launch(&mut self, start: Start, cx: &mut Context<Self>) {
        self.attempt += 1;
        let (asked, mut asks) = mpsc::unbounded_channel();
        let backend = cx.global::<SharedBackend>().clone();
        let prompter = Arc::new(AppPrompter {
            asked,
            backend: backend.clone(),
        });
        match backend.start(start, prompter) {
            Launch::Engine(running) => {
                self.phase = Phase::Opening;
                let arko::Running { opened, ended } = running;
                let attempt = self.attempt;
                // Handle startup before shutdown. Process each result once
                // and only while this attempt is current.
                self._tasks.push(cx.spawn(async move |this, cx| {
                    #[cfg(test)]
                    crate::testing::attempt_waits();
                    let opened = opened.await;
                    let open = this.update(cx, |this, cx| {
                        if this.attempt != attempt {
                            return false;
                        }
                        match opened {
                            Ok(Ok(seam)) => {
                                this.opened(seam, cx);
                                true
                            }
                            Ok(Err(error)) => {
                                this.failed(open_error(&error), cx);
                                false
                            }
                            Err(_) => {
                                this.failed("The session stopped as it opened.".into(), cx);
                                false
                            }
                        }
                    });
                    // After a failed start there's no shutdown to wait for.
                    // `failed` already reported the reason.
                    if !matches!(open, Ok(true)) {
                        return;
                    }
                    let end = ended.await;
                    this.update(cx, |this, cx| {
                        if this.attempt != attempt {
                            return;
                        }
                        match end {
                            // Reopen after a switch between Chat and Agent.
                            Ok(arko::RunEnd::Reopen) => this.reopen(cx),
                            Ok(_) => this.ended(cx),
                            // A panic can stop the engine without a shutdown
                            // result.
                            Err(_) => this.stopped(cx),
                        }
                    })
                    .ok();
                }));
                self._tasks.push(cx.spawn(async move |this, cx| {
                    while let Some(asked) = asks.recv().await {
                        let kept = this.update(cx, |this, cx| match asked {
                            Asked::Prompt(prompt) => this.prompted(prompt, cx),
                            Asked::Note(level, text) => cx.emit(LiveEvent::Note(level, text)),
                        });
                        if kept.is_err() {
                            break;
                        }
                    }
                }));
            }
            Launch::Sample(entry) => {
                self.set_entry(&entry);
                self.phase = Phase::Sample;
                self.drop_queued();
            }
            Launch::Refused(error) => self.phase = Phase::Failed(error.message()),
        }
    }

    fn failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.prompt = None;
        let cancelled = message == CANCELLED;
        self.phase = Phase::Failed(message.clone());
        self.drop_queued();
        cx.emit(LiveEvent::Failed((!cancelled).then_some(message)));
        LiveSessions::remove(cx.entity_id(), self.id.as_ref(), cx);
        cx.notify();
    }

    fn opened(&mut self, seam: arko::Seam, cx: &mut Context<Self>) {
        let arko::Seam {
            session,
            feed,
            status,
            details,
            input,
            requests,
            quit_asks,
            images,
            banner,
            pairing,
            ..
        } = seam;
        self.devices.pairing = Some(pairing);
        self.prompt = None;
        self.id = Some(SessionId(session.id.clone()));
        if self.mode == Mode::Agent {
            self.workspace = Some(session.workspace.clone());
        }
        self.reading = status.borrow().clone();
        self.apply_reading();
        // Questions already open on resume don't need a new notification.
        self.questions.known = feed
            .open_questions()
            .into_iter()
            .map(|question| question.id)
            .collect();
        self.questions.read(&self.reading.questions);
        self.approvals.read(&self.reading.approvals);
        self.follow_requests();
        // If the user closed the session during startup, only Quit is queued.
        for request in self.queued_requests.get_mut().drain(..) {
            let _ = requests.send(request);
        }
        self.link = Some(Link {
            info: session,
            feed: feed.clone(),
            _input: input,
            requests,
            details,
            images,
            banner,
        });
        if self.phase != Phase::Closing {
            self.phase = Phase::Open;
        }
        self.opened += 1;
        self.drain(feed, status, quit_asks, cx);
        self.update_indicator(cx);
        cx.emit(LiveEvent::Opened);
        cx.notify();
    }

    /// Collects engine updates in background tasks and applies them on the
    /// UI thread at most once per frame.
    fn drain(
        &mut self,
        feed: Feed,
        mut status: tokio::sync::watch::Receiver<Arc<Reading>>,
        mut quit_asks: mpsc::UnboundedReceiver<arko::QuitAsk>,
        cx: &mut Context<Self>,
    ) {
        let drained = Arc::new(Mutex::new(Drained::default()));
        let wake = Arc::new(Notify::new());
        self._feed.clear();
        self._feed.push(cx.background_spawn({
            let (drained, wake) = (drained.clone(), wake.clone());
            async move {
                // Subscribe off the UI thread because subscribing copies the
                // entire session history so far.
                let (snapshot, mut batches) = feed.subscribe_batched();
                // Track the latest summary for each worker in feed order to
                // pair each end with its summary.
                let mut latest: HashMap<String, WorkerSummary> = snapshot
                    .workers
                    .iter()
                    .map(|worker| (worker.id.clone(), worker.clone()))
                    .collect();
                {
                    let mut drained = lock(&drained);
                    drained.activity = Some(snapshot.activity);
                    drained.workers = snapshot.workers;
                }
                wake.notify_one();
                while let Some(batch) = batches.next().await {
                    let mut activity = None;
                    let mut workers = Vec::new();
                    let mut ended = Vec::new();
                    for update in batch {
                        match update {
                            Update::Activity => activity = Some(feed.activity()),
                            Update::Worker(worker) => {
                                latest.insert(worker.id.clone(), worker.clone());
                                workers.push(worker);
                            }
                            Update::WorkerEnded { id, .. } => {
                                let summary = latest.get(&id).cloned();
                                ended.push((id, summary));
                            }
                            _ => {}
                        }
                    }
                    if activity.is_none() && workers.is_empty() && ended.is_empty() {
                        continue;
                    }
                    {
                        let mut drained = lock(&drained);
                        if activity.is_some() {
                            drained.activity = activity;
                        }
                        drained.workers.extend(workers);
                        drained.ended.extend(ended);
                    }
                    wake.notify_one();
                }
            }
        }));
        self._feed.push(cx.background_spawn({
            let (drained, wake) = (drained.clone(), wake.clone());
            async move {
                while status.changed().await.is_ok() {
                    let reading = status.borrow_and_update().clone();
                    lock(&drained).reading = Some(reading);
                    wake.notify_one();
                }
            }
        }));
        self._feed.push(cx.background_spawn({
            let (drained, wake) = (drained.clone(), wake.clone());
            async move {
                while let Some(ask) = quit_asks.recv().await {
                    lock(&drained).quit_asks.push(ask);
                    wake.notify_one();
                }
            }
        }));
        self._feed.push(cx.spawn(async move |this, cx| {
            loop {
                wake.notified().await;
                let batch = std::mem::take(&mut *lock(&drained));
                // An earlier frame may have handled this update already.
                if batch.is_empty() {
                    continue;
                }
                if this.update(cx, |this, cx| this.apply(batch, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(FRAME).await;
            }
        }));
    }

    fn apply(&mut self, drained: Drained, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            self.applied += 1;
        }
        if let Some(reading) = drained.reading {
            self.reading = reading;
            self.apply_reading();
            if self.questions.read(&self.reading.questions) {
                cx.emit(LiveEvent::QuestionAsked);
            }
            let new = self.approvals.read(&self.reading.approvals);
            self.follow_requests();
            if new {
                cx.emit(LiveEvent::ApprovalRequested);
            }
            self.devices_read();
        }
        if let Some(activity) = drained.activity {
            let was = std::mem::replace(&mut self.activity, activity);
            let now = &self.activity;
            if !was.working && now.working {
                self.refresh_running = std::mem::take(&mut self.refresh_coming);
            }
            if was.working && !now.working {
                // Don't notify the user about a cache refresh message. The
                // turn may already be running when the reply arrives.
                self.refreshed_last = std::mem::take(&mut self.refresh_running)
                    || std::mem::take(&mut self.refresh_coming);
                cx.emit(LiveEvent::TurnEnded);
            }
        }
        for worker in drained.workers {
            match self.workers.iter_mut().find(|known| known.id == worker.id) {
                Some(known) => *known = worker,
                None => self.workers.push(worker),
            }
        }
        // The feed reports each worker's end once and skips workers that
        // finished before the session opened. Use the summary from that
        // moment because the worker may resume within the same batch.
        for (id, summary) in drained.ended {
            let summary =
                summary.or_else(|| self.workers.iter().find(|worker| worker.id == id).cloned());
            let end = summary.as_ref().and_then(WorkerEnd::of);
            // Suppress notifications for stops the user requested through
            // /stop-workers or confirmed when closing the session. An earlier
            // stop came from the engine, perhaps after an error Studio hadn't
            // displayed yet.
            let asked = self
                .stops
                .iter()
                .position(|stop| stop.id == id)
                .map(|at| self.stops.remove(at).at)
                .zip(summary.as_ref().and_then(|summary| summary.ended_at))
                .is_some_and(|(asked, ended)| ended >= asked);
            if let Some(end) = end
                && !(asked && end.how == Ended::Stopped)
            {
                cx.emit(LiveEvent::WorkerEnded(end));
            }
        }
        for ask in drained.quit_asks {
            self.quit_asked(ask, cx);
        }
        self.update_indicator(cx);
        cx.notify();
    }

    fn apply_reading(&mut self) {
        if !self.reading.title.is_empty() {
            self.title = self.reading.title.clone().into();
        }
        // Until the first status arrives, the settings are defaults.
        let (model, _) = conversation_model(&self.reading.models);
        if !model.is_empty() {
            self.model = arko::models::display_name(model).into();
        }
    }

    fn update_indicator(&self, cx: &mut App) {
        if let Some(id) = &self.id {
            let indicator = Indicator {
                working: self.activity.working,
                question: self.activity.question.is_some() || !self.open_questions().is_empty(),
                approval: !self.approvals().is_empty(),
            };
            LiveSessions::set_indicator(id, indicator, cx);
            LiveSessions::set_title(id, &self.title, cx);
        }
    }

    /// Reopens the session after the engine closes it to switch modes. The
    /// new engine connection uses the same entity so all windows keep
    /// displaying the session.
    fn reopen(&mut self, cx: &mut Context<Self>) {
        // A close during shutdown takes precedence over reopening. The engine
        // won't read the Quit queued after the mode switch.
        if self.phase == Phase::Closing {
            return self.ended(cx);
        }
        let Some(id) = self.id.clone() else {
            return self.ended(cx);
        };
        self.depart();
        self.launch(Start::Resume(id), cx);
        cx.notify();
    }

    /// Retires the current attempt by dropping the engine connection, feed,
    /// background tasks, requests, and local responses.
    ///
    /// Include message stays with the draft but forgets the requests. Each
    /// engine starts numbering at `a1`, so the same ID from the next engine
    /// refers to a different request.
    fn depart(&mut self) {
        // Name every field so adding one requires deciding whether to keep it
        // when the engine stops.
        let Self {
            // The next engine reopens the same session.
            key: _,
            id: _,
            title: _,
            mode: _,
            workspace: _,
            model: _,
            shown: _,
            touched_at: _,
            input_epoch: _,
            sharing_epoch: _,
            opened: _,
            attempt: _,
            sends: _,
            // `launch` sets the next phase.
            phase: _,
            link,
            reading,
            activity,
            // Each engine sends worker summaries again in its feed.
            workers: _,
            // Startup already sent the queued requests.
            queued_requests: _,
            // Prompts occur only during startup and clear when the session
            // opens.
            prompt: _,
            prompts: _,
            quit_ask,
            quit_agreed,
            questions,
            approvals,
            devices,
            // The switch belongs to the draft and survives the engine change.
            message: _,
            pending,
            // Stop requests apply only to the old engine's workers.
            stops,
            refresh_coming,
            refresh_running,
            refreshed_last,
            #[cfg(test)]
                applied: _,
            #[cfg(test)]
                refresh_answer: _,
            #[cfg(test)]
                followed: _,
            // Tasks from earlier engines finish when those engines stop.
            _tasks: _,
            _feed,
            _rename: _,
        } = self;
        *link = None;
        _feed.clear();
        *activity = Activity::default();
        questions.reopened();
        *approvals = Approvals::default();
        Arc::make_mut(reading).approvals.clear();
        // Only the old engine can admit these devices.
        *devices = Devices::default();
        Arc::make_mut(reading).devices.clear();
        pending.clear();
        stops.clear();
        // Both the quit prompt and the user's agreement to stop work refer to
        // jobs and workers from the old engine.
        *quit_ask = None;
        *quit_agreed = None;
        // A cache refresh turn belongs to the engine that started it.
        *refresh_coming = false;
        *refresh_running = false;
        *refreshed_last = false;
        self.follow_requests();
    }

    /// Switches the session to Chat or Agent between turns. The engine
    /// closes the session and Studio reopens it in mode `to` with the same
    /// conversation. Agent mode uses `folder` or the previous workspace if
    /// `folder` is `None`. The task explains any failure to switch.
    pub fn switch_mode(
        &mut self,
        to: Mode,
        folder: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let Some(link) = &self.link else {
            return Task::ready(Err("The session isn’t open.".to_string()));
        };
        let (reply, answer) = oneshot::channel();
        let request = arko::Request::SwitchMode {
            to: to.into(),
            workspace: folder.clone(),
            reply,
        };
        if link.requests.send(request).is_err() {
            return Task::ready(Err("The session has closed.".to_string()));
        }
        cx.spawn(async move |this, cx| {
            let answer = answer
                .await
                .unwrap_or_else(|_| Err("The session has closed.".to_string()));
            if answer.is_ok() {
                this.update(cx, |this, cx| {
                    this.mode = to;
                    if to == Mode::Agent && folder.is_some() {
                        this.workspace = folder;
                    }
                    cx.notify();
                })
                .ok();
            }
            answer
        })
    }

    /// Calculates the cost of rereading the conversation without its cache
    /// when switching to `to`. The calculation runs off the UI thread. The
    /// task returns `None` if the cost is unknown.
    pub fn switch_cost(&self, to: Mode, cx: &App) -> Task<Option<arko::details::SwitchCost>> {
        let Some(details) = self.link.as_ref().map(|link| link.details.clone()) else {
            return Task::ready(None);
        };
        cx.background_spawn(async move { details.switch_cost(to.into()) })
    }

    /// Refreshes the main agent's prompt cache between turns. If the
    /// provider supports an out-of-band refresh, the engine uses it.
    /// Otherwise it sends a short message and the transcript shows the
    /// reply as "Cache refreshed". The task returns the method used or the
    /// reason the refresh failed.
    pub fn refresh_cache(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Task<Result<arko::Refreshed, String>> {
        let answer = self.ask_refresh(cx);
        let attempt = self.attempt;
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            if answer == Ok(arko::Refreshed::Message) {
                // Only the engine that accepted the refresh runs its turn.
                this.update(cx, |this, _| {
                    if this.attempt == attempt {
                        this.refresh_coming = true;
                    }
                })
                .ok();
            }
            answer
        })
    }

    fn ask_refresh(&mut self, cx: &mut Context<Self>) -> Task<Result<arko::Refreshed, String>> {
        #[cfg(test)]
        if let Some(answer) = self.refresh_answer.clone() {
            return Task::ready(answer);
        }
        let Some(link) = &self.link else {
            return Task::ready(Err("The session isn’t open.".to_string()));
        };
        let (reply, answer) = oneshot::channel();
        if link
            .requests
            .send(arko::Request::RefreshCache { reply })
            .is_err()
        {
            return Task::ready(Err("The session has closed.".to_string()));
        }
        self.touched_at = crate::figures::now_ms();
        cx.background_spawn(async move {
            answer
                .await
                .unwrap_or_else(|_| Err("The session has closed.".to_string()))
        })
    }

    /// Returns whether the last completed turn was a cache refresh message.
    /// That turn needs no notification.
    pub fn turn_was_refresh(&self) -> bool {
        self.refreshed_last
    }

    /// Returns the last time the user viewed the session or sent input, in
    /// Unix milliseconds.
    pub fn touched_at(&self) -> i64 {
        self.touched_at
    }

    /// Creates an unopened test session with ID `id`.
    #[cfg(test)]
    pub fn for_tests(id: &str, cx: &mut App) -> Self {
        let mut this = Self::blank(cx);
        this.id = Some(SessionId(id.into()));
        this
    }

    /// Sets the workspace for an agent session in tests.
    #[cfg(test)]
    pub fn set_workspace(&mut self, workspace: PathBuf) {
        self.workspace = Some(workspace);
    }

    /// Sets the test session's mode to Chat or Agent.
    #[cfg(test)]
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// Applies `reading` and `activity` in a test as if the engine had sent
    /// them.
    #[cfg(test)]
    pub fn set_status(&mut self, reading: Reading, activity: Activity, cx: &mut Context<Self>) {
        self.apply(
            Drained {
                reading: Some(Arc::new(reading)),
                activity: Some(activity),
                ..Drained::default()
            },
            cx,
        );
    }

    /// Simulates worker summaries from the feed followed by the end of each
    /// worker listed in `ended`.
    #[cfg(test)]
    pub fn set_workers(
        &mut self,
        workers: Vec<WorkerSummary>,
        ended: &[&str],
        cx: &mut Context<Self>,
    ) {
        self.apply(
            Drained {
                workers,
                ended: ended.iter().map(|id| (id.to_string(), None)).collect(),
                ..Drained::default()
            },
            cx,
        );
    }

    /// Uses `feed` as the test session's own feed and follows it as if the
    /// engine had just opened the session.
    #[cfg(test)]
    pub fn follow_feed(&mut self, feed: Feed, cx: &mut Context<Self>) {
        let (_, status) = tokio::sync::watch::channel(self.reading.clone());
        let (_, quit_asks) = mpsc::unbounded_channel();
        self.followed = Some(feed.clone());
        self.drain(feed, status, quit_asks, cx);
    }

    /// Creates a new test session that hasn't opened yet and has no ID.
    #[cfg(test)]
    pub fn new_for_tests(cx: &mut App) -> Self {
        Self::blank(cx)
    }

    /// Takes the requests queued for the engine in a test.
    #[cfg(test)]
    pub fn take_requests(&mut self) -> Vec<arko::Request> {
        std::mem::take(self.queued_requests.get_mut())
    }

    /// Returns the input queued until the test session opens.
    #[cfg(test)]
    pub fn queued(&self) -> Vec<arko::Input> {
        self.queued_requests
            .borrow()
            .iter()
            .filter_map(|request| match request {
                arko::Request::Send { input, .. } => Some(input.clone()),
                _ => None,
            })
            .collect()
    }

    /// Takes queued input as the engine would in a test. Each input comes
    /// with a sender for the verdict.
    #[cfg(test)]
    pub fn read_sends(&mut self) -> Vec<(arko::Input, oneshot::Sender<arko::Verdict>)> {
        let (sends, others) = std::mem::take(self.queued_requests.get_mut())
            .into_iter()
            .partition(|request| matches!(request, arko::Request::Send { .. }));
        *self.queued_requests.get_mut() = others;
        sends
            .into_iter()
            .filter_map(|request| match request {
                arko::Request::Send { input, reply } => Some((input, reply)),
                _ => None,
            })
            .collect()
    }

    /// Takes the queued input with [`read_sends`](Self::read_sends) and
    /// replies to each send with `verdict`. Returns the input for the test.
    #[cfg(test)]
    pub fn answer_sends(
        &mut self,
        mut verdict: impl FnMut(&arko::Input) -> arko::Verdict,
    ) -> Vec<arko::Input> {
        self.read_sends()
            .into_iter()
            .map(|(input, reply)| {
                let _ = reply.send(verdict(&input));
                input
            })
            .collect()
    }

    /// Simulates reopening after a switch between Chat and Agent without
    /// starting the engine.
    #[cfg(test)]
    pub fn reopen_for_tests(&mut self) {
        self.depart();
        self.attempt += 1;
    }

    /// Simulates a failed attempt to open the session.
    #[cfg(test)]
    pub fn fail_for_tests(&mut self, cx: &mut Context<Self>) {
        self.failed("It didn’t open.".into(), cx);
    }

    /// Sets the time of the user's last interaction to `at` for tests.
    #[cfg(test)]
    pub fn set_touched_at(&mut self, at: i64) {
        self.touched_at = at;
    }

    /// Uses `answer` as the engine's response to each cache refresh in a
    /// test.
    #[cfg(test)]
    pub fn answer_refresh_with(&mut self, answer: Result<arko::Refreshed, String>) {
        self.refresh_answer = Some(answer);
    }

    fn ended(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Ended;
        self.drop_queued();
        self._feed.clear();
        self.activity = Activity::default();
        self.quit_ask = None;
        self.quit_agreed = None;
        LiveSessions::remove(cx.entity_id(), self.id.as_ref(), cx);
        cx.emit(LiveEvent::Ended);
        cx.notify();
    }

    /// Ends the session and notifies the window when the engine stops
    /// without reporting why.
    fn stopped(&mut self, cx: &mut Context<Self>) {
        cx.emit(LiveEvent::Refused(STOPPED.to_string()));
        self.ended(cx);
    }

    pub fn key(&self) -> u64 {
        self.key
    }

    pub fn id(&self) -> Option<&SessionId> {
        self.id.as_ref()
    }

    pub fn title(&self) -> &SharedString {
        &self.title
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn workspace(&self) -> Option<&PathBuf> {
        self.workspace.as_ref()
    }

    /// Returns the display name of the main agent's model.
    pub fn model(&self) -> &SharedString {
        &self.model
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Returns whether the session is opening, open, or closing. The session
    /// can accept input during these phases.
    pub fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Opening | Phase::Open | Phase::Closing)
    }

    /// Returns the opening number for the current feed. It changes each
    /// time the session reopens, including after a switch between Chat and
    /// Agent.
    pub fn opening(&self) -> u64 {
        self.opened
    }

    /// Returns the attempt number for input sent while the session is
    /// opening, open, or closing. Returns `None` otherwise.
    pub fn attempt(&self) -> Option<u64> {
        matches!(self.phase, Phase::Opening | Phase::Open | Phase::Closing).then_some(self.attempt)
    }

    /// Returns whether `attempt` is the current attempt and failed to open
    /// the session. In that case none of its queued input reached the
    /// engine.
    pub fn never_opened(&self, attempt: u64) -> bool {
        matches!(self.phase, Phase::Failed(_)) && attempt == self.attempt
    }

    pub fn link(&self) -> Option<&Link> {
        self.link.as_ref()
    }

    pub fn feed(&self) -> Option<&Feed> {
        let feed = self.link.as_ref().map(|link| &link.feed);
        #[cfg(test)]
        let feed = feed.or(self.followed.as_ref());
        feed
    }

    /// Returns the latest session status.
    pub fn reading(&self) -> &Arc<Reading> {
        &self.reading
    }

    pub fn activity(&self) -> &Activity {
        &self.activity
    }

    pub fn is_working(&self) -> bool {
        self.activity.working
    }

    /// Returns whether the previous model is writing its report for a
    /// change of the main agent's model. This counts as work. Arko refuses
    /// messages to the main agent until the report is ready.
    pub fn is_reporting(&self) -> bool {
        self.activity.reporting
    }

    /// Returns the question card while the agent waits for the user to
    /// answer. The question may come from Arko or from `wait`.
    pub fn question(&self) -> Option<&Question> {
        self.activity.question.as_ref()
    }

    /// Lists the agent's open questions in the order asked. Omits questions
    /// the user answered, dismissed, or replied to in Studio.
    pub fn open_questions(&self) -> Vec<&AgentQuestion> {
        self.reading
            .questions
            .iter()
            .filter(|question| !self.settled_question(&question.id))
            .collect()
    }

    /// Returns whether the user answered, dismissed, or replied to question
    /// `id` in Studio, even if the verdict is still pending.
    fn settled_question(&self, id: &str) -> bool {
        self.questions.settled.contains(id)
            || self
                .pending
                .iter()
                .any(|pending| pending.questions.iter().any(|settled| settled == id))
    }

    /// Returns the attempt number for the engine that issued the requests.
    /// Each engine numbers requests starting at `a1`, so IDs are unique
    /// only within an attempt.
    pub fn engine_attempt(&self) -> u64 {
        self.attempt
    }

    /// Returns the state of Include message in the session's approval tray.
    pub fn message_switch(&self) -> &MessageSwitch {
        &self.message
    }

    /// Updates Include message from the requests in the latest status. When
    /// a new request arrives, the reply excludes the existing draft unless
    /// the user chooses to include it.
    fn follow_requests(&mut self) {
        let ids = self
            .reading
            .approvals
            .iter()
            .map(|request| request.id.clone())
            .collect();
        let has_text = self.message.has_text();
        self.message.requests(ids, has_text);
    }

    /// Records whether the message box in the window displaying this
    /// session contains text.
    pub fn message_edited(&mut self, has_text: bool, cx: &mut Context<Self>) {
        let before = self.message.clone();
        self.message.edited(has_text);
        if self.message != before {
            cx.notify();
        }
    }

    /// Toggles Include message.
    pub fn flip_message(&mut self, cx: &mut Context<Self>) {
        self.message.flip();
        cx.notify();
    }

    /// Restores Include message when a draft returns to the message box.
    /// `has_text` indicates whether the box now contains text. The switch
    /// returns to its state at send time (`previous`) unless a new request
    /// has arrived since then.
    pub fn message_restored(
        &mut self,
        previous: &MessageSwitch,
        has_text: bool,
        cx: &mut Context<Self>,
    ) {
        self.message.restored(previous, has_text);
        cx.notify();
    }

    /// Forgets answers to device requests that are no longer pending.
    fn devices_read(&mut self) {
        let waiting: Vec<u64> = self
            .reading
            .devices
            .iter()
            .map(|request| request.id)
            .collect();
        self.devices.answered.retain(|id| waiting.contains(id));
    }

    /// Lists devices waiting to access the session's web page, oldest
    /// first. Omits requests already answered in Studio.
    pub fn devices(&self) -> Vec<&DeviceRequest> {
        self.reading
            .devices
            .iter()
            .filter(|request| !self.devices.answered.contains(&request.id))
            .collect()
    }

    /// Grants the device in request `id` access if `allow` is true and
    /// denies it otherwise. The card accepts clicks only after the user has
    /// had time to read the request (see [`crate::devices`]).
    pub fn answer_device(&mut self, id: u64, allow: bool, cx: &mut Context<Self>) {
        if self.devices.answered.contains(&id) {
            return;
        }
        if let Some(pairing) = &self.devices.pairing {
            pairing.answer(id, allow);
        }
        self.devices.answered.push(id);
        cx.notify();
    }

    /// Sets the pairing service for a test so devices can connect as they
    /// would with a running engine.
    #[cfg(test)]
    pub fn set_pairing(&mut self, pairing: Arc<arko::remote::Pairing>) {
        self.devices.pairing = Some(pairing);
    }

    /// Lists pending requests in the approval tray in arrival order. Omits
    /// requests already answered in Studio.
    pub fn approvals(&self) -> Vec<&ApprovalRequest> {
        self.reading
            .approvals
            .iter()
            .filter(|request| {
                !self.approvals.answered.contains(&request.id)
                    && !self
                        .pending
                        .iter()
                        .any(|pending| pending.approvals.contains(&request.id))
            })
            .collect()
    }

    /// Shows `requests` as devices waiting for web page access in previews
    /// and screenshots without a running session.
    #[doc(hidden)]
    pub fn show_devices(&mut self, requests: Vec<DeviceRequest>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.reading).devices = requests;
        self.devices_read();
        cx.notify();
    }

    /// Shows `requests` in the approval tray for previews and screenshots
    /// without a running session.
    #[doc(hidden)]
    pub fn show_approvals(&mut self, requests: Vec<ApprovalRequest>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.reading).approvals = requests;
        self.approvals.read(&self.reading.approvals);
        self.follow_requests();
        self.update_indicator(cx);
        cx.notify();
    }

    /// Returns the IDs of open questions attached to the message box. The
    /// next message answers them.
    pub fn attached_questions(&self) -> Vec<String> {
        self.questions
            .attached
            .iter()
            .filter(|id| !self.settled_question(id))
            .cloned()
            .collect()
    }

    /// Attaches the open questions to the message box so the next message
    /// answers them.
    pub fn attach_questions(&mut self, cx: &mut Context<Self>) {
        let open: Vec<String> = self
            .open_questions()
            .iter()
            .map(|question| question.id.clone())
            .collect();
        if open != self.questions.attached {
            self.questions.attached = open;
            cx.notify();
        }
    }

    /// Detaches the questions from the message box.
    pub fn detach_questions(&mut self, cx: &mut Context<Self>) {
        if !self.questions.attached.is_empty() {
            self.questions.attached.clear();
            cx.notify();
        }
    }

    /// Reattaches any questions in `ids` that are still open when a refused
    /// reply returns to the message box.
    pub fn reattach_questions(&mut self, ids: &[String], cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let attached = &self.questions.attached;
        let open: Vec<String> = self
            .open_questions()
            .iter()
            .map(|question| question.id.clone())
            .filter(|id| ids.contains(id) || attached.contains(id))
            .collect();
        self.questions.attached = open;
        cx.notify();
    }

    /// Returns the IDs of open questions the answer panel hasn't shown yet.
    pub fn unseen_questions(&self) -> Vec<String> {
        self.open_questions()
            .iter()
            .filter(|question| !self.questions.seen.contains(&question.id))
            .map(|question| question.id.clone())
            .collect()
    }

    /// Marks the open questions as seen in the answer panel.
    pub fn see_questions(&mut self) {
        let open: Vec<String> = self
            .open_questions()
            .iter()
            .map(|question| question.id.clone())
            .collect();
        self.questions.seen.extend(open);
    }

    /// Sets the session activity for previews and screenshots without a
    /// running session.
    #[doc(hidden)]
    pub fn show_activity(&mut self, activity: Activity, cx: &mut Context<Self>) {
        self.activity = activity;
        self.update_indicator(cx);
        cx.notify();
    }

    /// Sets the session models for previews and screenshots without a
    /// running session.
    #[doc(hidden)]
    pub fn show_models(&mut self, models: arko::remote::Models, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.reading).models = models;
        self.apply_reading();
        cx.notify();
    }

    /// Sets the agent's open questions for previews and screenshots without
    /// a running session.
    #[doc(hidden)]
    pub fn show_questions(&mut self, questions: Vec<AgentQuestion>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.reading).questions = questions;
        self.questions.read(&self.reading.questions);
        self.update_indicator(cx);
        cx.notify();
    }

    pub fn workers(&self) -> &[WorkerSummary] {
        &self.workers
    }

    /// Returns whether the conversation has started. After that, changing
    /// the main agent's model starts a new conversation that carries over
    /// the current one.
    pub fn has_started(&self) -> bool {
        // The first message creates a new session. Treat sample sessions as
        // existing conversations.
        self.reading.models.started || self.id.is_none() || self.phase == Phase::Sample
    }

    /// Records when a window starts (`true`) or stops (`false`) displaying
    /// the session.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if shown {
            self.shown += 1;
            // Mark notifications that arrived while the session was hidden as
            // read.
            if let Some(id) = &self.id {
                crate::notifications::mark_session_read(id, cx);
            }
            self.touched_at = crate::figures::now_ms();
        } else {
            self.shown = self.shown.saturating_sub(1);
        }
        self.update_indicator(cx);
        cx.notify();
    }

    /// Sends `input` to the engine or queues it until the session opens.
    /// Returns an error if the session can't accept the input.
    ///
    /// While waiting for the verdict, Studio hides any questions the
    /// input answers or dismisses and any approval requests it answers.
    /// They reappear if the engine refuses the input.
    pub fn send(&mut self, input: arko::Input, cx: &mut Context<Self>) -> Result<Sent, String> {
        match (&self.phase, &self.link) {
            (Phase::Open | Phase::Closing, Some(_)) | (Phase::Opening, _) => {}
            (Phase::Sample, _) => return Err("This sample session doesn’t run.".to_string()),
            (Phase::Failed(why), _) => return Err(why.clone()),
            _ => return Err("The session has closed.".to_string()),
        }
        let (reply, verdict) = oneshot::channel();
        let request = arko::Request::Send {
            input: input.clone(),
            reply,
        };
        match &self.link {
            Some(link) => link
                .requests
                .send(request)
                .map_err(|_| "The session has closed.".to_string())?,
            None => self.queued_requests.get_mut().push(request),
        }
        let id = self.sends;
        self.sends += 1;
        let questions = Questions::settled_by(&input);
        let approvals = Approvals::answered_by(&input);
        let stops = self.stopped_by(&input);
        self.stopping(&stops, false);
        self.questions
            .attached
            .retain(|attached| !questions.contains(attached));
        if !questions.is_empty() || !approvals.is_empty() || !stops.is_empty() {
            self.pending.push(Pending {
                id,
                questions,
                approvals,
                stops,
            });
        }
        self.touched_at = crate::figures::now_ms();
        self.changes();
        self.update_indicator(cx);
        cx.notify();
        let (told, heard) = oneshot::channel();
        cx.spawn(async move |this, cx| {
            let verdict = verdict.await.ok();
            this.update(cx, |this, cx| this.settle(id, verdict.as_ref(), cx))
                .ok();
            if let Some(verdict) = verdict {
                let _ = told.send(verdict);
            }
        })
        .detach();
        Ok(Sent {
            attempt: self.attempt,
            verdict: heard,
        })
    }

    /// Records the user's request to stop workers `ids`. `closing` marks
    /// stops requested to close the session. A repeated request keeps the
    /// original time.
    fn stopping(&mut self, ids: &[String], closing: bool) {
        let at = crate::figures::now_ms();
        for id in ids {
            if !self.stops.iter().any(|stop| stop.id == *id) {
                self.stops.push(Stop {
                    id: id.clone(),
                    at,
                    closing,
                });
            }
        }
    }

    /// Returns the IDs of running workers stopped by `/stop-workers` in
    /// `input`. The command alone stops all workers. With an ID, it stops
    /// that worker and all its descendants.
    fn stopped_by(&self, input: &arko::Input) -> Vec<String> {
        let text = match input {
            arko::Input::Message(message) => message.text.as_str(),
            arko::Input::Line(line) => line.as_str(),
            _ => return Vec::new(),
        };
        let mut words = text.split_whitespace();
        if words.next() != Some("/stop-workers") {
            return Vec::new();
        }
        let named = words.next();
        let under = |worker: &WorkerSummary, named: &str| {
            let mut at = Some(worker);
            // The chain of leads can't be longer than the list of workers.
            for _ in 0..=self.workers.len() {
                let Some(worker) = at else {
                    return false;
                };
                if worker.id == named {
                    return true;
                }
                at = worker
                    .parent
                    .as_deref()
                    .and_then(|parent| self.workers.iter().find(|known| known.id == parent));
            }
            false
        };
        self.workers
            .iter()
            .filter(|worker| worker.state.is_active())
            .filter(|worker| named.is_none_or(|named| under(worker, named)))
            .map(|worker| worker.id.clone())
            .collect()
    }

    /// Applies the engine's verdict for send `id`. Acceptance settles the
    /// affected questions and approvals. Refusal reopens them. Sends from
    /// an earlier attempt have no effect.
    ///
    /// `None` means the engine stopped before replying. The input may have
    /// reached it, so the session checks the feed if available to see which
    /// questions and approvals are still open.
    fn settle(&mut self, id: u64, verdict: Option<&arko::Verdict>, cx: &mut Context<Self>) {
        let Some(at) = self.pending.iter().position(|pending| pending.id == id) else {
            return;
        };
        let Pending {
            questions,
            approvals,
            stops,
            ..
        } = self.pending.remove(at);
        if matches!(verdict, Some(arko::Verdict::Refused(_))) {
            self.stops.retain(|stop| !stops.contains(&stop.id));
        }
        let (questions, approvals) = match (verdict, self.feed()) {
            (Some(arko::Verdict::Accepted { .. }), _) | (None, None) => (questions, approvals),
            (Some(arko::Verdict::Refused(_)), _) => (Vec::new(), Vec::new()),
            (_, Some(feed)) => {
                let open: Vec<String> = feed
                    .open_questions()
                    .into_iter()
                    .map(|question| question.id)
                    .collect();
                let waiting: Vec<String> = feed
                    .approvals()
                    .into_iter()
                    .map(|request| request.id)
                    .collect();
                (
                    questions
                        .into_iter()
                        .filter(|id| !open.contains(id))
                        .collect(),
                    approvals
                        .into_iter()
                        .filter(|id| !waiting.contains(id))
                        .collect(),
                )
            }
            (Some(_), None) => (questions, approvals),
        };
        self.questions.settled.extend(questions);
        self.approvals.answered.extend(approvals);
        self.update_indicator(cx);
        cx.notify();
    }

    /// Drops requests queued for startup and refuses the sends because the
    /// session won't read them.
    fn drop_queued(&mut self) {
        for request in self.queued_requests.get_mut().drain(..) {
            if let arko::Request::Send { reply, .. } = request {
                let _ = reply.send(arko::Verdict::closed());
            }
        }
    }

    /// Asks the engine to rename the session. An empty title restores the
    /// conversation's name.
    pub fn rename(&mut self, title: String, cx: &mut Context<Self>) {
        let Some(link) = &self.link else {
            return;
        };
        let (reply, answer) = oneshot::channel();
        if link
            .requests
            .send(arko::Request::Rename {
                title: title.clone(),
                reply,
            })
            .is_err()
        {
            return;
        }
        if !title.trim().is_empty() {
            self.title = title.trim().to_string().into();
            cx.notify();
        }
        self._rename = Some(cx.spawn(async move |this, cx| {
            if let Ok(Err(why)) = answer.await {
                this.update(cx, |_, cx| cx.emit(LiveEvent::Refused(why)))
                    .ok();
            }
        }));
    }

    pub(crate) fn sharing_epoch(&self) -> u64 {
        self.sharing_epoch.get()
    }

    /// Builds `request` with a reply sender and submits it to the engine.
    /// The task returns the reply or explains why none arrived.
    pub(crate) fn request<T: Send + 'static>(
        &self,
        request: impl FnOnce(oneshot::Sender<Result<T, String>>) -> arko::Request,
        cx: &App,
    ) -> Task<Result<T, String>> {
        let (reply, answer) = oneshot::channel();
        let request = request(reply);
        if matches!(request, arko::Request::StopWebPage { .. }) {
            self.sharing_epoch
                .set(self.sharing_epoch.get().wrapping_add(1));
            self.queued_requests
                .borrow_mut()
                .retain(|request| !matches!(request, arko::Request::ShareWebPage { .. }));
        }
        if let Some(link) = &self.link {
            if link.requests.send(request).is_err() {
                return Task::ready(Err("The session has closed.".to_string()));
            }
        } else if self.phase == Phase::Opening {
            self.queued_requests.borrow_mut().push(request);
        } else {
            return Task::ready(Err("The session isn’t open.".to_string()));
        }
        cx.background_spawn(async move {
            answer
                .await
                .unwrap_or_else(|_| Err("The session has closed.".to_string()))
        })
    }

    /// Moves a running call from [`Reading::movable`] to the background.
    /// The agent continues working and receives the result when the job
    /// ends. A failure triggers [`LiveEvent::Refused`] with the reason.
    pub fn move_call(&self, item: u64, cx: &mut Context<Self>) {
        let answer = self.request(|reply| arko::Request::MoveCall { item, reply }, cx);
        Self::refuse_on_error(answer, cx);
    }

    /// Stops the background job identified by `job` in the job summary. If
    /// the engine refuses, [`LiveEvent::Refused`] reports why.
    pub fn stop_job(&self, job: &str, cx: &mut Context<Self>) {
        let Ok(job) = job.parse::<uuid::Uuid>() else {
            return;
        };
        let answer = self.request(|reply| arko::Request::StopJob { job, reply }, cx);
        Self::refuse_on_error(answer, cx);
    }

    /// Emits [`LiveEvent::Refused`] with the reason if `answer` fails.
    fn refuse_on_error(answer: Task<Result<(), String>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Err(why) = answer.await {
                this.update(cx, |_, cx| cx.emit(LiveEvent::Refused(why)))
                    .ok();
            }
        })
        .detach();
    }

    /// Rewinds the conversation to just before the user's message `item`
    /// and sends `message` in its place. Call this between turns when no
    /// workers are running.
    pub fn edit(&self, item: u64, message: arko::Message, cx: &App) -> Task<Result<(), String>> {
        self.changes();
        self.request(
            |reply| arko::Request::Edit {
                item,
                message,
                reply,
            },
            cx,
        )
    }

    /// Resends the user's latest message to get a new reply.
    pub fn regenerate(&self, cx: &App) -> Task<Result<(), String>> {
        self.changes();
        self.request(|reply| arko::Request::Regenerate { reply }, cx)
    }

    /// Records that Studio sent a request that changes the conversation.
    fn changes(&self) {
        self.input_epoch.set(self.input_epoch.get() + 1);
    }

    /// Counts requests from Studio that change the conversation. Any read
    /// that predates the latest such request is out of date.
    pub fn input_epoch(&self) -> u64 {
        self.input_epoch.get()
    }

    /// Returns the current saved conversation for export. If a running
    /// session could still add to it, the engine explains when to export
    /// instead. If the session ended or failed to open, Studio reads the
    /// saved conversation off the UI thread.
    pub fn saved_conversation(
        &self,
        root: PathBuf,
        cx: &App,
    ) -> Task<Result<arko::sessions::SavedConversation, String>> {
        match self.phase {
            Phase::Opening | Phase::Open | Phase::Closing => {
                self.request(|reply| arko::Request::ExportConversation { reply }, cx)
            }
            Phase::Sample | Phase::Ended | Phase::Failed(_) => {
                let id = self.id.clone();
                cx.background_spawn(async move {
                    let id = id.ok_or("There is no conversation to export yet.")?;
                    arko::sessions::conversation(&root, id.as_str(), None)
                })
            }
        }
    }

    /// Copies the conversation into a new session up to but excluding the
    /// user's message `before`. `None` copies the whole conversation. The
    /// task returns the new session ID.
    pub fn branch(&self, before: Option<u64>, cx: &App) -> Task<Result<SessionId, String>> {
        let branching = self.request(|reply| arko::Request::Branch { before, reply }, cx);
        cx.background_spawn(async move { branching.await.map(SessionId) })
    }

    /// Returns the entry to display for a branch until the session list
    /// refreshes. The engine copies the mode, folder, and model from this
    /// session.
    pub fn branch_entry(&self, id: SessionId) -> SessionEntry {
        SessionEntry {
            id,
            title: format!("Branch of {}", self.title),
            mode: self.mode,
            workspace: self.workspace.clone(),
            model: self.reading.models.main.clone(),
            main_model: self.reading.models.main.clone(),
            created: std::time::SystemTime::now(),
            last_active: None,
            conversations: Vec::new(),
            holder: None,
            had_workers: false,
        }
    }

    /// Counts the background tasks draining the test session's feed. Only
    /// one feed's tasks should remain.
    #[cfg(test)]
    pub(crate) fn feed_tasks(&self) -> usize {
        self._feed.len()
    }

    /// Prompts the user in a test as the engine would.
    #[cfg(test)]
    pub fn ask(
        &mut self,
        kind: PromptKind,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<PromptAnswer> {
        let (reply, answer) = oneshot::channel();
        self.prompted(Prompt { kind, reply }, cx);
        answer
    }

    /// Handles a startup prompt. If the user is already closing the
    /// session, Studio replies with Cancel instead of showing a dialog.
    fn prompted(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        if self.phase == Phase::Closing {
            let _ = prompt.reply.send(PromptAnswer::Cancel);
            return;
        }
        self.prompts += 1;
        self.prompt = Some((PromptId(self.prompts), prompt));
        cx.emit(LiveEvent::Prompt);
        cx.notify();
    }

    /// Returns the kind of prompt awaiting the user's answer, if any.
    pub fn prompt(&self) -> Option<&PromptKind> {
        self.prompt.as_ref().map(|(_, prompt)| &prompt.kind)
    }

    /// Returns the ID of the prompt awaiting the user's answer, if any.
    pub fn prompt_id(&self) -> Option<PromptId> {
        self.prompt.as_ref().map(|(id, _)| *id)
    }

    /// Answers prompt `id` if it's still pending and returns whether it was
    /// answered.
    pub fn answer_prompt(
        &mut self,
        id: PromptId,
        answer: PromptAnswer,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.prompt_id() != Some(id) {
            return false;
        }
        if let Some((_, prompt)) = self.prompt.take() {
            let _ = prompt.reply.send(answer);
            cx.notify();
        }
        true
    }

    /// Lists the jobs and workers that closing the session would stop
    /// according to the current status.
    pub fn running_work(&self) -> arko::QuitAsk {
        arko::QuitAsk {
            jobs: self.reading.jobs.clone(),
            workers: self.reading.workers_running.clone(),
        }
    }

    /// Returns the jobs and workers the engine is asking to stop before
    /// quitting.
    pub fn quit_ask(&self) -> Option<&arko::QuitAsk> {
        self.quit_ask.as_ref()
    }

    /// Closes the session. `agreed` lists the jobs and workers the user
    /// agreed to stop. If the engine finds more work running, it asks
    /// again through [`LiveEvent::QuitAsked`].
    pub fn close(&mut self, agreed: arko::QuitAsk, cx: &mut Context<Self>) {
        self.sharing_epoch
            .set(self.sharing_epoch.get().wrapping_add(1));
        if matches!(self.phase, Phase::Opening | Phase::Open | Phase::Closing) {
            let workers: Vec<String> = agreed.workers.iter().map(|(id, _)| id.clone()).collect();
            self.stopping(&workers, true);
        }
        match &self.phase {
            Phase::Opening => {
                // Close as soon as the session opens. Discard queued input
                // first or a new session's first message would still reach
                // the model. Cancel any prompt that appears before startup
                // finishes.
                self.drop_queued();
                self.queued_requests
                    .get_mut()
                    .push(quit(arko::Input::Quit(Some(Vec::new()))));
                self.quit_agreed = Some(agreed);
                self.phase = Phase::Closing;
                if let Some((_, prompt)) = self.prompt.take() {
                    let _ = prompt.reply.send(PromptAnswer::Cancel);
                }
            }
            Phase::Open | Phase::Closing => {
                let jobs = agreed.jobs.iter().map(|job| job.job_id).collect();
                self.quit_agreed = Some(agreed);
                self.phase = Phase::Closing;
                if let Some(link) = &self.link {
                    let _ = link.requests.send(quit(arko::Input::Quit(Some(jobs))));
                }
            }
            Phase::Sample | Phase::Failed(_) => {
                if let Some(id) = &self.id {
                    cx.global::<SharedBackend>().closed(id);
                }
                self.ended(cx);
            }
            Phase::Ended => {}
        }
        cx.notify();
    }

    /// Cancels the user's request to close the session.
    pub fn cancel_close(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Closing {
            self.phase = Phase::Open;
        }
        self.stops.retain(|stop| !stop.closing);
        self.quit_ask = None;
        self.quit_agreed = None;
        cx.notify();
    }

    /// Confirms the user's agreement to stop the jobs and workers the
    /// engine asked about.
    pub fn agree_to_quit(&mut self, cx: &mut Context<Self>) {
        if let Some(ask) = self.quit_ask.take() {
            self.close(ask, cx);
        }
    }

    fn quit_asked(&mut self, ask: arko::QuitAsk, cx: &mut Context<Self>) {
        let covered = self.quit_agreed.as_ref().is_some_and(|agreed| {
            ask.jobs
                .iter()
                .all(|job| agreed.jobs.iter().any(|seen| seen.job_id == job.job_id))
                && ask
                    .workers
                    .iter()
                    .all(|worker| agreed.workers.contains(worker))
        });
        if covered {
            // The user already agreed to stop all this work.
            self.close(ask, cx);
        } else {
            self.quit_ask = Some(ask);
            cx.emit(LiveEvent::QuitAsked);
        }
    }
}

/// The message shown if Arko stops before returning a verdict. The input
/// may still have reached the engine.
pub const NO_VERDICT: &str =
    "Arko stopped before saying whether it went. Check the transcript before you send it again.";

/// The message shown when the engine stops without reporting why and the
/// session ends.
const STOPPED: &str = "Arko stopped unexpectedly. Open the session to go on.";

/// Wraps a quit request in a send to preserve input order. Nothing waits
/// for its verdict.
fn quit(input: arko::Input) -> arko::Request {
    let (reply, _) = oneshot::channel();
    arko::Request::Send { input, reply }
}

/// Shortens the first words of `text` using Arko's session naming rules.
/// The result serves as a new session's title until the engine names it.
fn first_line(text: &str) -> SharedString {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let short = arko::session_names::short_name(line);
    if short.is_empty() {
        "New session".into()
    } else {
        short.into()
    }
}

/// Returns the model for the next message in `/model` format and the effort
/// level if Arko reports it. After `/resume`, either can differ from the
/// defaults for new conversations. If Arko omits the current conversation's
/// model, this returns the defaults instead.
pub fn conversation_model(models: &arko::remote::Models) -> (&str, Option<&str>) {
    let (model, effort) = if models.conversation.is_empty() {
        (&models.main, &models.main_effort)
    } else {
        (&models.conversation, &models.conversation_effort)
    };
    (
        model,
        Some(effort.as_str()).filter(|effort| !effort.is_empty()),
    )
}

/// Explains to the user why the session couldn't open.
fn open_error(error: &arko::OpenError) -> String {
    match error {
        arko::OpenError::Locked {
            holder: Some(holder),
        } => format!(
            "It’s open in {}, so close it there first.",
            holder.describe()
        ),
        arko::OpenError::Locked { holder: None } => {
            "It’s open in another copy of Arko, so close it there first.".to_string()
        }
        arko::OpenError::Failed(message) if message == CANCELLED => CANCELLED.to_string(),
        other => crate::backend::sentence(&other.to_string()),
    }
}

/// Starts the app's list of open sessions.
pub fn init(cx: &mut App) {
    cx.set_global(LiveSessions::default());
}

#[cfg(test)]
mod tests {
    use super::{Drained, LiveEvent, LiveSession, LiveSessions, Phase, first_line};
    use arko::remote::{Activity, Reading};
    use gpui_kit::{AppContext as _, TestAppContext};
    use std::sync::Arc;

    /// When a session is open in the terminal, Studio reports why the
    /// backend refused to start it and excludes it from the running
    /// sessions.
    #[gpui_kit::test]
    fn a_session_the_backend_refuses_isnt_kept_running(cx: &mut TestAppContext) {
        let backend = crate::backend::FakeBackend::sample("/arko", std::time::SystemTime::now());
        let held = crate::backend::Backend::sessions(&backend)
            .unwrap()
            .into_iter()
            .find(|entry| entry.holder.is_some())
            .unwrap();
        cx.update(|cx| {
            super::init(cx);
            cx.set_global(crate::backend::SharedBackend(std::sync::Arc::new(backend)));
        });
        let session = cx.update(|cx| LiveSession::resume(&held, cx));
        cx.read(|cx| {
            assert!(matches!(session.read(cx).phase(), Phase::Failed(_)));
            assert!(LiveSessions::all(cx).is_empty());
        });
    }

    /// The session reports each completed turn and each new question once.
    /// Questions answered in Studio disappear from the open list
    /// immediately.
    #[gpui_kit::test]
    fn turns_and_questions_are_told_as_they_change(cx: &mut TestAppContext) {
        use crate::questions::question;

        cx.update(super::init);
        let session = cx.new(|cx| {
            let mut session = LiveSession::blank(cx);
            session.id = Some(crate::backend::SessionId("s1".into()));
            session
        });
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&session, move |_, event: &LiveEvent, _| {
                heard.borrow_mut().push(event.clone())
            })
            .detach();
        });
        let apply = |cx: &mut TestAppContext, working: bool, open: &[&str]| {
            session.update(cx, |session, cx| {
                session.apply(
                    Drained {
                        reading: Some(Arc::new(Reading {
                            questions: open
                                .iter()
                                .map(|id| question(id, "Tabs or spaces?"))
                                .collect(),
                            ..Reading::default()
                        })),
                        activity: Some(Activity {
                            working,
                            ..Activity::default()
                        }),
                        ..Drained::default()
                    },
                    cx,
                )
            })
        };
        let indicator = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                super::LiveSessions::indicator(&crate::backend::SessionId("s1".into()), cx)
            })
        };
        apply(cx, true, &["q1"]);
        assert!(indicator(cx).question && indicator(cx).working);
        apply(cx, true, &["q1", "q2"]);
        apply(cx, true, &["q2"]);
        apply(cx, false, &["q2"]);
        assert_eq!(
            *heard.borrow(),
            [
                LiveEvent::QuestionAsked,
                LiveEvent::QuestionAsked,
                LiveEvent::TurnEnded
            ]
        );
        session
            .update(cx, |session, cx| {
                session.send(arko::Input::DismissQuestions(vec!["q2".into()]), cx)
            })
            .unwrap();
        assert!(cx.read(|cx| session.read(cx).open_questions().is_empty()));
        // The question stays hidden before and after the status catches up.
        apply(cx, false, &["q2"]);
        assert!(cx.read(|cx| session.read(cx).open_questions().is_empty()));
        apply(cx, false, &[]);
        assert!(!indicator(cx).question);
    }

    /// The draft survives a switch between Chat and Agent. Include message
    /// tracks the draft, but a request from the new engine makes the switch
    /// visible and off. The answer excludes the draft.
    #[gpui_kit::test]
    fn a_reopen_keeps_the_drafts_include_message(cx: &mut TestAppContext) {
        cx.update(super::init);
        let session = cx.new(|cx| LiveSession::blank(cx));
        session.update(cx, |session, cx| {
            session.message_edited(true, cx);
            session.depart();
            let request = crate::approvals::request(serde_json::json!({
                "id": "after-reopen", "batch": 1,
                "approval": {"kind": "worker_billing", "model": "Opus 5.5", "task": "Review"}
            }));
            let reading = Reading {
                approvals: vec![request],
                ..Reading::default()
            };
            session.set_status(reading, Activity::default(), cx);
            let shown = session.message_switch().has_text();
            // Answering checks the message box again.
            session.message_edited(true, cx);
            assert_eq!((shown, session.message_switch().includes()), (true, false));
        });
    }

    /// Each engine numbers requests from `a1`. A new engine's `a1` is a
    /// different request and resets the manual choice.
    #[gpui_kit::test]
    fn a_new_engines_request_is_new_whatever_its_id(cx: &mut TestAppContext) {
        cx.update(super::init);
        let session = cx.new(|cx| LiveSession::blank(cx));
        session.update(cx, |session, cx| {
            let request = crate::approvals::request(serde_json::json!({
                "id": "a1", "batch": 1,
                "approval": {"kind": "worker_billing", "model": "Opus 5.5", "task": "Review"}
            }));
            session.message_edited(true, cx);
            session.show_approvals(vec![request.clone()], cx);
            session.flip_message(cx);
            assert!(session.message_switch().includes());
            session.depart();
            assert!(session.approvals().is_empty(), "its requests went with it");
            let reading = Reading {
                approvals: vec![request],
                ..Reading::default()
            };
            session.set_status(reading, Activity::default(), cx);
            assert!(!session.message_switch().includes());
        });
    }

    /// A message started after a request from the new engine goes with the
    /// answer, just as it would without a change of engine.
    #[gpui_kit::test]
    fn a_message_started_after_a_reopens_request_goes_with_it(cx: &mut TestAppContext) {
        cx.update(super::init);
        let session = cx.new(|cx| LiveSession::blank(cx));
        session.update(cx, |session, cx| {
            session.message_edited(true, cx);
            session.depart();
            session.message_edited(false, cx);
            let request = crate::approvals::request(serde_json::json!({
                "id": "a1", "batch": 1,
                "approval": {"kind": "worker_billing", "model": "Opus 5.5", "task": "Review"}
            }));
            let reading = Reading {
                approvals: vec![request],
                ..Reading::default()
            };
            session.set_status(reading, Activity::default(), cx);
            session.message_edited(true, cx);
            assert!(session.message_switch().includes());
        });
    }

    /// Each new request in the approval tray triggers one notification.
    /// Answering removes it immediately. It stays if the answer can't be
    /// sent and reappears if the engine refuses the answer.
    #[gpui_kit::test]
    fn requests_for_approval_are_told_once(cx: &mut TestAppContext) {
        cx.update(super::init);
        let session = cx.new(|cx| {
            let mut session = LiveSession::blank(cx);
            session.id = Some(crate::backend::SessionId("s1".into()));
            session
        });
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&session, move |_, event: &LiveEvent, _| {
                heard.borrow_mut().push(event.clone())
            })
            .detach();
        });
        let apply = |cx: &mut TestAppContext, waiting: &[&str]| {
            let approvals = waiting
                .iter()
                .map(|id| {
                    crate::approvals::request(serde_json::json!({
                        "id": id, "batch": 1,
                        "approval": {"kind": "worker_billing", "model": "Opus 5.5", "task": "Review"}
                    }))
                })
                .collect();
            session.update(cx, |session, cx| {
                session.apply(
                    Drained {
                        reading: Some(Arc::new(Reading {
                            approvals,
                            ..Reading::default()
                        })),
                        ..Drained::default()
                    },
                    cx,
                )
            })
        };
        let waiting = |cx: &mut TestAppContext| -> Vec<String> {
            cx.read(|cx| {
                session
                    .read(cx)
                    .approvals()
                    .iter()
                    .map(|request| request.id.clone())
                    .collect()
            })
        };
        apply(cx, &["a1"]);
        apply(cx, &["a1", "a2"]);
        apply(cx, &["a2"]);
        assert_eq!(
            *heard.borrow(),
            [LiveEvent::ApprovalRequested, LiveEvent::ApprovalRequested]
        );
        let answer = |id: &str| {
            arko::Input::AnswerApprovals(arko::approvals::ApprovalAnswers {
                choices: vec![arko::approvals::ApprovalChoice {
                    id: id.into(),
                    approve: true,
                    option: false,
                }],
                words: None,
            })
        };
        // Requests stay in the tray if the session failed to open.
        session.update(cx, |session, _| {
            session.phase = Phase::Failed("It didn’t open.".into())
        });
        assert!(
            session
                .update(cx, |session, cx| session.send(answer("a2"), cx))
                .is_err()
        );
        assert_eq!(waiting(cx), ["a2"]);
        session.update(cx, |session, _| session.phase = Phase::Opening);
        session
            .update(cx, |session, cx| session.send(answer("a2"), cx))
            .unwrap();
        assert!(waiting(cx).is_empty());
        let [(_, reply)] = session
            .update(cx, |session, _| session.read_sends())
            .try_into()
            .unwrap();
        reply
            .send(arko::Verdict::refused(
                arko::RefusalKind::TooLong,
                "Shorten the note.",
            ))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(waiting(cx), ["a2"]);
        session
            .update(cx, |session, cx| session.send(answer("a2"), cx))
            .unwrap();
        assert!(waiting(cx).is_empty());
        // The request stays hidden before and after the status catches up.
        apply(cx, &["a2"]);
        assert!(waiting(cx).is_empty());
        apply(cx, &[]);
        assert_eq!(heard.borrow().len(), 2);
    }

    /// The UI applies a burst of updates in one or two batches, at most one
    /// per frame regardless of the burst size. Here another thread sends
    /// 4,000 changes in turn state and 50 status updates.
    #[gpui_kit::test]
    fn a_burst_from_the_engine_is_applied_at_most_once_a_frame(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(super::init);
        let feed = arko::remote::Feed::new("main");
        let (status, statuses) =
            tokio::sync::watch::channel(std::sync::Arc::new(arko::remote::Reading::default()));
        let (_quit, quit_asks) = tokio::sync::mpsc::unbounded_channel();
        let session = cx.new(|cx| {
            let mut session = LiveSession::blank(cx);
            session.drain(feed.clone(), statuses, quit_asks, cx);
            session
        });
        let frame = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            let applied = cx.read(|cx| session.read(cx).applied);
            cx.executor().advance_clock(super::FRAME);
            applied
        };
        // The background subscription has received the initial feed
        // snapshot.
        frame(cx);
        let before = frame(cx);
        std::thread::spawn({
            let feed = feed.clone();
            move || {
                for turn in 0..2000 {
                    feed.turn_started();
                    feed.turn_ended("", None);
                    if turn % 40 == 0 {
                        status.send_modify(|reading| {
                            std::sync::Arc::make_mut(reading).title = format!("Turn {turn}")
                        });
                    }
                }
            }
        })
        .join()
        .unwrap();
        let mut last = before;
        for _ in 0..5 {
            let applied = frame(cx);
            assert!(applied - last <= 1, "more than one change in a frame");
            last = applied;
        }
        assert!(
            last - before <= 2,
            "{} changes for one burst",
            last - before
        );
        assert_eq!(
            cx.read(|cx| session.read(cx).title.to_string()),
            "Turn 1960"
        );
        assert!(!cx.read(|cx| session.read(cx).is_working()));
    }

    /// The feed reports each worker's end once with the full error if it
    /// failed. Workers that ended before the session opened need no
    /// notification.
    #[gpui_kit::test]
    fn a_workers_end_is_told_once_with_its_whole_error(cx: &mut TestAppContext) {
        use arko::remote::WorkerChange;

        cx.executor().allow_parking();
        cx.update(super::init);
        let feed = arko::remote::Feed::new("main");
        feed.turn_started();
        feed.worker("r0", "Review", WorkerChange::Started);
        feed.worker("r0", "", WorkerChange::Finished { report: "Old." });
        feed.worker("r1", "Count", WorkerChange::Started);
        let (_status, statuses) =
            tokio::sync::watch::channel(std::sync::Arc::new(arko::remote::Reading::default()));
        let (_quit, quit_asks) = tokio::sync::mpsc::unbounded_channel();
        let session = cx.new(|cx| {
            let mut session = LiveSession::blank(cx);
            session.drain(feed.clone(), statuses, quit_asks, cx);
            session
        });
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&session, move |_, event: &LiveEvent, _| {
                heard.borrow_mut().push(event.clone())
            })
            .detach();
        });
        let frame = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            cx.executor().advance_clock(super::FRAME);
            cx.run_until_parked();
        };
        frame(cx);
        assert_eq!(*heard.borrow(), []);
        let error = "the model failed after 3 tries\nThe last was a 429, wait a minute.";
        feed.worker("r1", "", WorkerChange::Failed { error });
        frame(cx);
        assert_eq!(
            *heard.borrow(),
            [LiveEvent::WorkerEnded(super::WorkerEnd {
                id: "r1".into(),
                parent: None,
                how: super::Ended::Failed,
                detail: Some(error.into()),
            })]
        );
    }

    /// A stop with a reason triggers one notification with the full reason.
    /// This includes errors a new message can resolve, even if the worker
    /// resumes before the next frame. A stop without a reason triggers
    /// none.
    #[gpui_kit::test]
    fn a_stop_is_told_with_the_summary_it_ended_with(cx: &mut TestAppContext) {
        use arko::remote::WorkerChange;

        cx.executor().allow_parking();
        cx.update(super::init);
        let feed = arko::remote::Feed::new("main");
        feed.turn_started();
        feed.worker("r1", "Count", WorkerChange::Started);
        feed.worker("r2", "Review", WorkerChange::Started);
        let (_status, statuses) =
            tokio::sync::watch::channel(std::sync::Arc::new(arko::remote::Reading::default()));
        let (_quit, quit_asks) = tokio::sync::mpsc::unbounded_channel();
        let session = cx.new(|cx| {
            let mut session = LiveSession::blank(cx);
            session.drain(feed.clone(), statuses, quit_asks, cx);
            session
        });
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&session, move |_, event: &LiveEvent, _| {
                heard.borrow_mut().push(event.clone())
            })
            .detach();
        });
        let frame = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            cx.executor().advance_clock(super::FRAME);
            cx.run_until_parked();
        };
        frame(cx);
        let reason = "OpenAI request failed (invalid_api_key, status 401): Incorrect API key provided.\nIt wasn't retried, since a retry would fail the same way.";
        feed.worker("r1", "", WorkerChange::Stopped { reason });
        feed.worker("r1", "", WorkerChange::Started);
        feed.worker("r2", "", WorkerChange::Stopped { reason: "" });
        frame(cx);
        assert_eq!(
            *heard.borrow(),
            [LiveEvent::WorkerEnded(super::WorkerEnd {
                id: "r1".into(),
                parent: None,
                how: super::Ended::Stopped,
                detail: Some(reason.into()),
            })]
        );
        let running = cx.read(|cx| {
            session
                .read(cx)
                .workers()
                .iter()
                .find(|worker| worker.id == "r1")
                .map(|worker| worker.state)
        });
        assert_eq!(running, Some(arko::remote::WorkerState::Running));
    }

    /// Studio suppresses notifications for stops the user requested here,
    /// including a worker and its descendants, all workers, or workers
    /// stopped on close.
    ///
    /// Other stops with a reason still trigger notifications. This includes
    /// a later stop of the same worker, a stop named in a refused send, and
    /// a stop that preceded the user's request.
    #[gpui_kit::test]
    fn a_stop_the_user_asked_for_here_is_no_news(cx: &mut TestAppContext) {
        use arko::remote::{WorkerState, WorkerSummary};

        cx.update(super::init);
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.subscribe(&session, move |_, event: &LiveEvent, _| {
                if let LiveEvent::WorkerEnded(end) = event {
                    heard.borrow_mut().push(end.id.clone());
                }
            })
            .detach();
        });
        let worker = |id: &str, parent: Option<&str>, state, reason: Option<&str>| {
            let mut worker = WorkerSummary::new(id);
            worker.state = state;
            worker.parent = parent.map(str::to_string);
            worker.error = reason.map(str::to_string);
            worker.ended_at = (state == WorkerState::Stopped).then(crate::figures::now_ms);
            worker
        };
        let running =
            |id: &str, parent: Option<&str>| worker(id, parent, WorkerState::Running, None);
        let stopped = |id: &str, parent: Option<&str>, reason: &str| {
            worker(id, parent, WorkerState::Stopped, Some(reason))
        };
        let workers = |cx: &mut TestAppContext, workers: Vec<WorkerSummary>, ended: &[&str]| {
            session.update(cx, |session, cx| session.set_workers(workers, ended, cx));
            cx.run_until_parked();
        };
        let send = |cx: &mut TestAppContext, text: &str| {
            session
                .update(cx, |session, cx| {
                    let message = arko::Message {
                        text: text.into(),
                        ..Default::default()
                    };
                    session.send(arko::Input::Message(message), cx)
                })
                .unwrap();
        };
        const ERROR: &str =
            "OpenAI request failed (invalid_api_key, status 401): Incorrect API key provided.";
        workers(
            cx,
            vec![
                running("r1", None),
                running("r2", Some("r1")),
                running("r3", None),
            ],
            &[],
        );
        // Stopping r1 also stops its child.
        send(cx, "/stop-workers r1");
        workers(
            cx,
            vec![
                stopped("r1", None, "the user stopped the worker"),
                stopped("r2", Some("r1"), "its lead r1 was stopped"),
                stopped("r3", None, ERROR),
            ],
            &["r1", "r2", "r3"],
        );
        assert_eq!(*heard.borrow(), ["r3"]);
        // A message restarts r1. An error then stops it.
        workers(cx, vec![running("r1", None)], &[]);
        workers(cx, vec![stopped("r1", None, ERROR)], &["r1"]);
        assert_eq!(*heard.borrow(), ["r3", "r1"]);
        workers(cx, vec![running("r1", None), running("r4", None)], &[]);
        send(cx, "/stop-workers");
        workers(
            cx,
            vec![
                stopped("r1", None, "the user stopped the workers"),
                stopped("r4", None, "the user stopped the workers"),
            ],
            &["r1", "r4"],
        );
        assert_eq!(*heard.borrow(), ["r3", "r1"]);
        // A refused send stops no workers.
        workers(cx, vec![running("r5", None)], &[]);
        send(cx, "/stop-workers r5");
        session.update(cx, |session, _| session.drop_queued());
        cx.run_until_parked();
        workers(cx, vec![stopped("r5", None, ERROR)], &["r5"]);
        assert_eq!(*heard.borrow(), ["r3", "r1", "r5"]);
        // The engine stopped the worker before the user asked, but Studio
        // hadn't displayed the stop yet.
        let before = |mut summary: WorkerSummary| {
            summary.ended_at = summary.ended_at.map(|ended| ended - 1_000);
            summary
        };
        workers(cx, vec![running("r7", None)], &[]);
        send(cx, "/stop-workers r7");
        workers(cx, vec![before(stopped("r7", None, ERROR))], &["r7"]);
        assert_eq!(*heard.borrow(), ["r3", "r1", "r5", "r7"]);
        // Closing stops running workers. An earlier stop still triggers a
        // notification.
        workers(cx, vec![running("r6", None), running("r8", None)], &[]);
        session.update(cx, |session, cx| {
            let agreed = arko::QuitAsk {
                jobs: Vec::new(),
                workers: vec![("r6".into(), None), ("r8".into(), None)],
            };
            session.close(agreed, cx)
        });
        workers(
            cx,
            vec![
                stopped("r6", None, "the user stopped Arko"),
                before(stopped("r8", None, ERROR)),
            ],
            &["r6", "r8"],
        );
        assert_eq!(*heard.borrow(), ["r3", "r1", "r5", "r7", "r8"]);
        // Arko asks about a worker outside the original agreement. Until
        // the user agrees, a stop isn't user-requested.
        workers(cx, vec![running("r9", None)], &[]);
        session.update(cx, |session, cx| {
            let ask = arko::QuitAsk {
                jobs: Vec::new(),
                workers: vec![("r9".into(), None)],
            };
            session.quit_asked(ask, cx)
        });
        assert!(cx.read(|cx| session.read(cx).quit_ask().is_some()));
        workers(cx, vec![stopped("r9", None, ERROR)], &["r9"]);
        assert_eq!(*heard.borrow(), ["r3", "r1", "r5", "r7", "r8", "r9"]);
    }

    #[test]
    fn a_new_sessions_title_is_its_first_line() {
        assert_eq!(
            first_line("\n  Count the pears.\nThen the apples."),
            "Count the pears."
        );
        assert_eq!(first_line("   "), "New session");
        assert_eq!(
            first_line("Fix the flaky scroll test in the sidebar"),
            "Fix the flaky scroll test in…"
        );
        assert_eq!(first_line(&"a".repeat(200)).chars().count(), 30);
    }
}
