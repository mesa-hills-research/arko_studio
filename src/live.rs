//! The sessions running in this app: each on arko's engine, on threads of
//! its own, several at once, whichever window shows them.
//!
//! A [`LiveSession`] holds what the app keeps of a session's seam: where its
//! input goes, its feed and its figures. Everything the app sends goes with
//! [`arko::Request::Send`], in the order sent, and the engine answers each
//! send with what became of it ([`Sent`]). What the engine says (the feed's
//! activity and workers, the status, its questions before quitting) is
//! drained on background tasks and applied on the UI thread at most once a
//! frame, so the engine never waits for the interface and a burst of
//! updates is one change. Switching the window to another session leaves
//! this one running, and the sidebar shows what it does.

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

/// How often at most what a session's engine says reaches the interface:
/// once a frame.
pub const FRAME: Duration = Duration::from_millis(16);

/// How often a view reads the session's details again while it shows
/// them. A command can change them (a handover size for a model or a
/// worker) without the status or the feed saying so.
pub const DETAILS_EVERY: Duration = Duration::from_secs(1);

/// What a session's indicators in the sidebar show: only what is unusual.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Indicator {
    /// A turn runs.
    pub working: bool,
    /// The agent asked a question that waits for an answer.
    pub question: bool,
    /// A request waits in the approval tray.
    pub approval: bool,
}

/// The sessions open in this app, shared by its windows.
#[derive(Default)]
pub struct LiveSessions {
    sessions: Vec<Entity<LiveSession>>,
    indicators: HashMap<SessionId, Indicator>,
    /// Each session's name as its engine gave it last, which the sidebar
    /// lists again for when it changes (a model's name arrives while the
    /// window shows another session).
    titles: HashMap<SessionId, SharedString>,
}

impl Global for LiveSessions {}

impl LiveSessions {
    /// The session `id`, if it is open in this app.
    pub fn find(id: &SessionId, cx: &App) -> Option<Entity<LiveSession>> {
        cx.global::<Self>()
            .sessions
            .iter()
            .find(|session| session.read(cx).id.as_ref() == Some(id))
            .cloned()
    }

    /// Every session open in this app.
    pub fn all(cx: &App) -> Vec<Entity<LiveSession>> {
        cx.global::<Self>().sessions.clone()
    }

    /// What the sidebar shows of the session `id`.
    pub fn indicator(id: &SessionId, cx: &App) -> Indicator {
        cx.global::<Self>()
            .indicators
            .get(id)
            .copied()
            .unwrap_or_default()
    }

    /// The names of the sessions open in this app, as their engines gave
    /// them last.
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

    /// The ids of the sessions open in this app.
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

    /// Forgets the session `entity` (with `id`), called while it updates.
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

    /// Shows `indicator` for the session `id` (previews and screenshots,
    /// where no session runs). A running session sets its own.
    #[doc(hidden)]
    pub fn set_indicator(id: &SessionId, indicator: Indicator, cx: &mut App) {
        if cx.global::<Self>().indicators.get(id) != Some(&indicator) {
            cx.update_global::<Self, _>(|this, _| {
                this.indicators.insert(id.clone(), indicator);
            });
        }
    }
}

/// Where a session is.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// The engine opens it: credentials, MCP servers, the workflow.
    Opening,
    Open,
    /// A sample session that shows but doesn't run (the fake backend).
    Sample,
    /// Asked to quit: the engine stops what it started.
    Closing,
    /// Its engine shut down.
    Ended,
    /// It didn't open: why, for the user.
    Failed(String),
}

/// What the app keeps of an open session's seam.
#[derive(Clone)]
pub struct Link {
    pub info: arko::SessionInfo,
    pub feed: Feed,
    /// Held, because the engine takes its input closing as the end of the
    /// session. What the app sends goes with `requests`.
    _input: mpsc::UnboundedSender<arko::Input>,
    requests: mpsc::UnboundedSender<arko::Request>,
    pub details: Arc<arko::details::Details>,
    /// The images of the session's messages and tools, by the ids the feed
    /// gives them.
    pub images: arko::images::Images,
    /// The session's facts as it opened (its MCP servers, skills and
    /// indexes in a line each).
    pub banner: arko::Banner,
}

/// What a session asks of the window that shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveEvent {
    Opened,
    /// It didn't open (`None` when the user cancelled).
    Failed(Option<String>),
    /// It asks for credentials or MCP approval: [`LiveSession::prompt`].
    Prompt,
    /// Arko said this as the session opened.
    Note(arko::Level, String),
    /// It asks whether to stop its jobs and workers to quit:
    /// [`LiveSession::quit_ask`].
    QuitAsked,
    Ended,
    TurnEnded,
    QuestionAsked,
    /// A request came to the approval tray.
    ApprovalRequested,
    /// A request to the engine failed: the sentence to show.
    Refused(String),
    /// A worker reported, failed, or stopped with a reason, unless the user
    /// stopped it here.
    WorkerEnded(WorkerEnd),
}

/// A send the session took, or keeps until it opens.
pub struct Sent {
    /// The attempt to open the session that takes it
    /// ([`LiveSession::attempt`]). Its verdict is of no concern to a later
    /// one.
    pub attempt: u64,
    /// What became of it. It closes without one when the engine stopped
    /// before it said, so the send may have gone.
    pub verdict: oneshot::Receiver<arko::Verdict>,
}

/// What a send settles here, the questions it answers or dismisses and
/// the approval requests it answers, while its verdict is to come. They're
/// hidden meanwhile, settled once it's accepted, and open again once it's
/// refused. A refused send stops none of the workers it names either.
struct Pending {
    /// Which send it is.
    id: u64,
    questions: Vec<String>,
    approvals: Vec<String>,
    stops: Vec<String>,
}

/// A worker the user stopped from here, whose end is to come.
struct Stop {
    id: String,
    /// When they asked (Unix milliseconds).
    at: i64,
    /// To close the session, which they may still take back.
    closing: bool,
}

/// How a worker's run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Reported,
    Failed,
    /// Stopped, by an error a message may get past (an expired login, a
    /// usage limit), its lead, or the user.
    Stopped,
}

/// A worker that reported, failed or stopped, as a notification tells of
/// it.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkerEnd {
    /// Its ID, such as `r2`.
    pub id: String,
    /// The worker that started it, when a worker did and not the main agent.
    pub parent: Option<String>,
    pub how: Ended,
    /// The first line of its report, or why it failed or stopped (the whole
    /// error or reason is read here, its first line is shown).
    pub detail: Option<String>,
}

impl WorkerEnd {
    /// How `worker` ended, if it reported, failed, or stopped with a reason.
    /// A stop without one says nothing a notification could.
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
            // The error is whole, `last` is cut short.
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

/// What a session asks as it opens.
pub enum PromptKind {
    /// The credentials it can't open without.
    Credentials(Credentials),
    /// Whether to start the project's MCP servers.
    Mcp(McpRequest),
}

/// The credentials a session can't open without, and for a key, where the
/// user can give it.
#[derive(Debug, Clone, PartialEq)]
pub struct Credentials {
    pub need: arko::Need,
    /// Where a key that meets the need goes, or None when no key does (a
    /// login or a CLI).
    pub key: Option<KeyEntry>,
}

/// Where the user gives a key a session asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEntry {
    /// In the dialog, which saves it in the keyring.
    Dialog,
    /// In the environment Arko Studio starts in, since no keyring is
    /// reachable to save it in.
    Environment,
}

impl Credentials {
    /// What the dialog for `need` offers. For a need a key meets, it reads
    /// whether the keyring can save one, as the session found it when it
    /// started, and for any other it doesn't read the keyring. It may wait
    /// for the keyring: call it off the UI thread.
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
    /// The project's `.mcp.json`.
    pub file: PathBuf,
    /// Each server's name and command.
    pub servers: Vec<(String, String)>,
    /// Servers left out (approved or refused before, or invalid).
    pub skipped: Vec<String>,
}

/// The user's answer to a [`Prompt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptAnswer {
    /// Check the credentials again.
    Again,
    /// Don't open the session.
    Cancel,
    /// Start the MCP servers (`Some(true)`), not (`Some(false)`), both
    /// remembered by arko. `None`: not this time, asked again next time.
    Mcp(Option<bool>),
}

/// Tells a prompt from those asked before and after it, so that an answer
/// goes only to the prompt it was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptId(u64);

/// A question the engine waits on.
pub struct Prompt {
    pub kind: PromptKind,
    reply: oneshot::Sender<PromptAnswer>,
}

/// What the prompter sends the interface.
enum Asked {
    Prompt(Prompt),
    Note(arko::Level, String),
}

/// What an open session asks for and says, into the app: the engine's
/// side of the prompts, on its threads.
struct AppPrompter {
    asked: mpsc::UnboundedSender<Asked>,
    backend: SharedBackend,
}

/// What a cancelled prompt makes the open fail with, so the window says
/// nothing more.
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

/// What the background tasks drained since the interface last looked.
#[derive(Default)]
struct Drained {
    reading: Option<Arc<Reading>>,
    activity: Option<Activity>,
    workers: Vec<WorkerSummary>,
    /// The workers that ended, which the feed tells once, right after the
    /// summary of the end, by ID with that summary. A summary of the same
    /// worker going on may follow in the same batch.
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

/// What the user did with the agent's questions in this app, beside what
/// the engine's status says of them.
#[derive(Default)]
struct Questions {
    /// Answered, dismissed or replied to here, and taken: hidden until the
    /// status no longer lists them open.
    settled: std::collections::HashSet<String>,
    /// Attached to the message box ("Replying to 2 questions"), in the order
    /// asked.
    attached: Vec<String>,
    /// Shown in the answer panel.
    seen: std::collections::HashSet<String>,
    /// The questions open when the session opened, and those the status
    /// listed since.
    known: std::collections::HashSet<String>,
}

impl Questions {
    /// Takes the open questions of a new status. Returns whether one of
    /// them is new.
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

    /// The questions `input` answers, dismisses or replies to.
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

    /// Forgets the session's questions, which open anew with it.
    fn reopened(&mut self) {
        *self = Self::default();
    }
}

/// The devices that wait to be let in to the session's web page, beside
/// what the engine's status says of them.
#[derive(Default)]
struct Devices {
    /// The engine's pairing, which lets them in.
    pairing: Option<Arc<arko::remote::Pairing>>,
    /// The requests answered here, until the status drops them.
    answered: Vec<u64>,
}

/// What the user did with the requests in the approval tray in this app,
/// beside what the engine's status says of them.
#[derive(Default)]
struct Approvals {
    /// Answered here, and taken: hidden until the status no longer lists
    /// them.
    answered: std::collections::HashSet<String>,
    /// The requests the status listed since the session opened.
    known: std::collections::HashSet<String>,
}

impl Approvals {
    /// Takes the requests of a new status. Returns whether one of them is
    /// new.
    fn read(&mut self, waiting: &[ApprovalRequest]) -> bool {
        self.answered
            .retain(|id| waiting.iter().any(|request| request.id == *id));
        let mut new = false;
        for request in waiting {
            new |= self.known.insert(request.id.clone());
        }
        new
    }

    /// The requests `input` answers.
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

/// A session open in this app.
pub struct LiveSession {
    /// Tells this one from the others, before it has an id.
    key: u64,
    /// `None` for a new session until the engine created it.
    id: Option<SessionId>,
    title: SharedString,
    mode: Mode,
    /// The folder an agent session works in.
    workspace: Option<PathBuf>,
    /// The main agent's model, as people say it.
    model: SharedString,
    phase: Phase,
    link: Option<Link>,
    reading: Arc<Reading>,
    activity: Activity,
    workers: Vec<WorkerSummary>,
    /// How many windows show it.
    shown: usize,
    /// What the app sent and asked while the session opens, in order, sent
    /// once it opens.
    queued_requests: std::cell::RefCell<Vec<arko::Request>>,
    /// A Stop or Close invalidates earlier Share completions in every window.
    sharing_epoch: std::cell::Cell<u64>,
    prompt: Option<(PromptId, Prompt)>,
    /// Counts the prompts asked, which [`PromptId`] tells apart.
    prompts: u64,
    quit_ask: Option<arko::QuitAsk>,
    /// What the user agreed to stop to close it.
    quit_agreed: Option<arko::QuitAsk>,
    /// What the user did with the agent's questions in this app.
    questions: Questions,
    /// What the user did with the approval tray's requests in this app,
    /// for as long as one engine runs the session.
    approvals: Approvals,
    /// The devices that wait to be let in to the session's web page, as
    /// this app answers them, for as long as one engine runs the session.
    devices: Devices,
    /// Whether an approval answer takes the message box's text (arko's
    /// rules). It describes the session's draft, which outlives an engine
    /// (a switch between Chat and Agent keeps it), and follows the
    /// session's own requests, whichever window shows the session or none.
    message: MessageSwitch,
    /// When the user last sent it something or looked at it, in Unix
    /// milliseconds: cache reminders leave sessions alone after an hour.
    touched_at: i64,
    /// Counts what this app sent that changes the conversation (input,
    /// edits, messages sent again), so that a read of it made before one
    /// of them can tell it's out of date.
    input_epoch: std::cell::Cell<u64>,
    /// Counts the times it opened: each opening is a new feed.
    opened: u64,
    /// Counts the attempts to open it, each start and each reopen. What is
    /// sent belongs to the attempt current then, which retires when it
    /// fails, ends or gives way to the next.
    attempt: u64,
    /// What the sends whose verdicts are to come settle here.
    pending: Vec<Pending>,
    /// The workers running that the user stopped from here, until each
    /// one's end comes. A stop after they asked is no news.
    stops: Vec<Stop>,
    /// Counts the sends, which [`Pending`] tells apart.
    sends: u64,
    /// The cache is kept warm with a short message: the next turn (or the
    /// one running) is that message's.
    refresh_coming: bool,
    /// The turn running is the cache refresh's message.
    refresh_running: bool,
    /// The last turn to end was a cache refresh's.
    refreshed_last: bool,
    /// How many times what was drained was applied (tests).
    #[cfg(test)]
    applied: usize,
    /// What a refresh of its cache answers (tests).
    #[cfg(test)]
    refresh_answer: Option<Result<arko::Refreshed, String>>,
    /// The feed it follows without having opened (tests).
    #[cfg(test)]
    followed: Option<Feed>,
    _tasks: Vec<Task<()>>,
    /// The tasks draining the feed it has open: dropped with that feed.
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

    /// Opens the saved session `entry` in this app.
    pub fn resume(entry: &SessionEntry, cx: &mut App) -> Entity<Self> {
        let mut this = Self::blank(cx);
        this.set_entry(entry);
        Self::start(this, Start::Resume(entry.id.clone()), cx)
    }

    /// Creates a new session, which sends `first` as soon as it opens. The
    /// send is kept until then, `Err` when the session can't take it.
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
        // One the backend refused to start doesn't run, so it has nothing
        // to tell the user later either.
        let runs = !matches!(session.read(cx).phase, Phase::Failed(_));
        if runs {
            LiveSessions::add(session.clone(), cx);
        }
        session.update(cx, |session, cx| session.update_indicator(cx));
        // Its turns and questions reach the user away from it, and so does
        // its cache's lapse.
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
                // The attempt's opening, then its end, in that order, each
                // taken once and only while the attempt is the session's.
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
                    // One that didn't open has no end to wait for, and
                    // `failed` said why.
                    if !matches!(open, Ok(true)) {
                        return;
                    }
                    let end = ended.await;
                    this.update(cx, |this, cx| {
                        if this.attempt != attempt {
                            return;
                        }
                        match end {
                            // It switched between Chat and Agent: it opens again.
                            Ok(arko::RunEnd::Reopen) => this.reopen(cx),
                            Ok(_) => this.ended(cx),
                            // It stopped without saying how (it panicked).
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
        // The questions open as it opens (a resumed session's) aren't news.
        self.questions.known = feed
            .open_questions()
            .into_iter()
            .map(|question| question.id)
            .collect();
        self.questions.read(&self.reading.questions);
        self.approvals.read(&self.reading.approvals);
        self.follow_requests();
        // Closed before it opened, only the quit is queued.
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

    /// Drains what the engine says on background tasks, and applies it on
    /// the UI thread at most once a frame.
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
                // Subscribing copies the session's history so far: never on
                // the UI thread.
                let (snapshot, mut batches) = feed.subscribe_batched();
                // Each worker's latest summary, in the feed's order, for the
                // summary each end comes with.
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
                // A wake-up whose news an earlier frame took already.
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
                // A cache refresh's message is no news for the user (its
                // answer may come while its turn already runs).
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
        // The feed tells of an end once, when it happens, and not of the
        // workers that had ended when the session opened. The summary it
        // ended with says how, since the worker may go on in the same batch.
        for (id, summary) in drained.ended {
            let summary =
                summary.or_else(|| self.workers.iter().find(|worker| worker.id == id).cloned());
            let end = summary.as_ref().and_then(WorkerEnd::of);
            // A stop after the user asked for it here, with /stop-workers or
            // by agreeing to stop it to close the session, is no news. One
            // before is the engine's own, such as an error's, which the app
            // hadn't drawn yet.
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
        // (Before the engine's first status, the settings are the default's.)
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

    /// Opens the session again after its engine closed it to switch modes:
    /// a new seam, the same entity, so every window keeps showing it.
    fn reopen(&mut self, cx: &mut Context<Self>) {
        // The user asked to close it as its engine shut down to reopen, so
        // it has closed. (The Quit queued behind the switch is never read.)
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

    /// Its seam goes, with the feed, the tasks that drained it, its
    /// requests and what it settled here, so the attempt that opened it
    /// retires. Include message stays with the draft, which stays, and
    /// forgets the requests, since arko numbers each engine's from a1 and
    /// the next engine's are other requests.
    fn depart(&mut self) {
        // Every field is named, so that a new one has to say whether it
        // outlives the engine.
        let Self {
            // The session itself, which the next engine opens.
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
            // `launch` sets it next.
            phase: _,
            link,
            reading,
            activity,
            // Each engine's feed sends them again.
            workers: _,
            // They went as the engine opened.
            queued_requests: _,
            // Asked only while an engine opens, and cleared once it has.
            prompt: _,
            prompts: _,
            quit_ask,
            quit_agreed,
            questions,
            approvals,
            devices,
            // It describes the draft, which outlives the engine.
            message: _,
            pending,
            // That engine's workers.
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
            // The tasks of earlier engines, which end with them.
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
        // Its devices wait for that engine, which lets them in.
        *devices = Devices::default();
        Arc::make_mut(reading).devices.clear();
        pending.clear();
        stops.clear();
        // What that engine asked about quitting, and what the user agreed
        // to stop, name its jobs and workers.
        *quit_ask = None;
        *quit_agreed = None;
        // A refresh's turn is that engine's.
        *refresh_coming = false;
        *refresh_running = false;
        *refreshed_last = false;
        self.follow_requests();
    }

    /// Switches the session between Chat and Agent (between turns): the
    /// engine closes it and it opens again in `to`, the conversation going
    /// on in place. An agent works in `folder` (none: where it worked
    /// before). The task says why not, if not.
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

    /// What switching to `to` costs (the conversation re-read without its
    /// cache), worked out off the UI thread, `None` when not known.
    pub fn switch_cost(&self, to: Mode, cx: &App) -> Task<Option<arko::details::SwitchCost>> {
        let Some(details) = self.link.as_ref().map(|link| link.details.clone()) else {
            return Task::ready(None);
        };
        cx.background_spawn(async move { details.switch_cost(to.into()) })
    }

    /// Keeps the main agent's prompt cache warm (between turns): out of
    /// band where the provider allows, else with a short message whose
    /// reply the transcript shows as "Cache refreshed". The task says how,
    /// or why not.
    pub fn refresh_cache(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Task<Result<arko::Refreshed, String>> {
        let answer = self.ask_refresh(cx);
        let attempt = self.attempt;
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            if answer == Ok(arko::Refreshed::Message) {
                // The engine that took it runs its turn, not a later one.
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

    /// Whether the last turn to end was the message that kept the cache
    /// warm (no news for the user).
    pub fn turn_was_refresh(&self) -> bool {
        self.refreshed_last
    }

    /// When the user last sent it something or looked at it (Unix
    /// milliseconds).
    pub fn touched_at(&self) -> i64 {
        self.touched_at
    }

    /// A session that hasn't opened, with the id `id` (tests).
    #[cfg(test)]
    pub fn for_tests(id: &str, cx: &mut App) -> Self {
        let mut this = Self::blank(cx);
        this.id = Some(SessionId(id.into()));
        this
    }

    /// Works in `workspace`, as an agent session does (tests).
    #[cfg(test)]
    pub fn set_workspace(&mut self, workspace: PathBuf) {
        self.workspace = Some(workspace);
    }

    /// Is a chat or an agent session (tests).
    #[cfg(test)]
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// Takes `reading` and `activity` as if the engine had sent them
    /// (tests).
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

    /// Takes `workers` as if the feed had sent their summaries, then the
    /// end of those in `ended` (tests).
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

    /// Follows `feed` as if the engine had opened with it, and takes it as
    /// its own (tests).
    #[cfg(test)]
    pub fn follow_feed(&mut self, feed: Feed, cx: &mut Context<Self>) {
        let (_, status) = tokio::sync::watch::channel(self.reading.clone());
        let (_, quit_asks) = mpsc::unbounded_channel();
        self.followed = Some(feed.clone());
        self.drain(feed, status, quit_asks, cx);
    }

    /// A new session that hasn't opened, so it has no id yet (tests).
    #[cfg(test)]
    pub fn new_for_tests(cx: &mut App) -> Self {
        Self::blank(cx)
    }

    /// Takes the requests waiting for the engine (tests).
    #[cfg(test)]
    pub fn take_requests(&mut self) -> Vec<arko::Request> {
        std::mem::take(self.queued_requests.get_mut())
    }

    /// What was sent and is kept until it opens (tests).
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

    /// Takes the sends kept until it opens, with where each one's verdict
    /// goes, as the engine would read them (tests).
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

    /// Takes the sends as [`read_sends`](Self::read_sends) does, and answers
    /// each with `verdict` (tests). Gives back what was sent.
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

    /// Makes it as if it opened again, as after a switch between Chat and
    /// Agent, without opening (tests).
    #[cfg(test)]
    pub fn reopen_for_tests(&mut self) {
        self.depart();
        self.attempt += 1;
    }

    /// Makes it as if its attempt to open failed (tests).
    #[cfg(test)]
    pub fn fail_for_tests(&mut self, cx: &mut Context<Self>) {
        self.failed("It didn’t open.".into(), cx);
    }

    /// Makes it as if the user last touched it at `at` (tests).
    #[cfg(test)]
    pub fn set_touched_at(&mut self, at: i64) {
        self.touched_at = at;
    }

    /// Answers each refresh of its cache with `answer`, as the engine would
    /// (tests).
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

    /// Its engine stopped without saying how, so it has ended, and the
    /// window says so.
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

    /// The main agent's model, as people say it.
    pub fn model(&self) -> &SharedString {
        &self.model
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Whether it runs, or is about to: input reaches it.
    pub fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Opening | Phase::Open | Phase::Closing)
    }

    /// Which opening of the session its feed is: it changes when the session
    /// opens again (after switching between Chat and Agent).
    pub fn opening(&self) -> u64 {
        self.opened
    }

    /// The attempt to open it that takes what is sent now, while one runs
    /// (it opens, is open or closes).
    pub fn attempt(&self) -> Option<u64> {
        matches!(self.phase, Phase::Opening | Phase::Open | Phase::Closing).then_some(self.attempt)
    }

    /// Whether the attempt `attempt` failed to open it, so nothing sent to
    /// it went.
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

    /// Its latest status.
    pub fn reading(&self) -> &Arc<Reading> {
        &self.reading
    }

    pub fn activity(&self) -> &Activity {
        &self.activity
    }

    pub fn is_working(&self) -> bool {
        self.activity.working
    }

    /// The old model writes its report for a switch of the main agent's
    /// model (it works too). Arko refuses messages to the main agent
    /// meanwhile.
    pub fn is_reporting(&self) -> bool {
        self.activity.reporting
    }

    /// The question card the agent waits on, while it waits for the
    /// user's answer (a question asked with `wait`, or Arko's own).
    pub fn question(&self) -> Option<&Question> {
        self.activity.question.as_ref()
    }

    /// The agent's open questions, in the order asked, without those the
    /// user answered, dismissed or replied to here.
    pub fn open_questions(&self) -> Vec<&AgentQuestion> {
        self.reading
            .questions
            .iter()
            .filter(|question| !self.settled_question(&question.id))
            .collect()
    }

    /// Whether the question `id` was answered, dismissed or replied to
    /// here, taken or not yet.
    fn settled_question(&self, id: &str) -> bool {
        self.questions.settled.contains(id)
            || self
                .pending
                .iter()
                .any(|pending| pending.questions.iter().any(|settled| settled == id))
    }

    /// The attempt whose engine the requests belong to. Each engine numbers
    /// its own from a1, so a request is known by its ID within one.
    pub fn engine_attempt(&self) -> u64 {
        self.attempt
    }

    /// Include message for the session's approval tray.
    pub fn message_switch(&self) -> &MessageSwitch {
        &self.message
    }

    /// Include message follows the requests the status lists now. One it
    /// hasn't seen is new, so the draft that was there doesn't go with its
    /// answer unless the user says so.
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

    /// The session's message box has text, or not, as the window showing
    /// it says.
    pub fn message_edited(&mut self, has_text: bool, cx: &mut Context<Self>) {
        let before = self.message.clone();
        self.message.edited(has_text);
        if self.message != before {
            cx.notify();
        }
    }

    /// Turns Include message over.
    pub fn flip_message(&mut self, cx: &mut Context<Self>) {
        self.message.flip();
        cx.notify();
    }

    /// Words a send took came back to the message box, which has text or
    /// not (`has_text`). Include message is as it was for them, `previous`
    /// as the send took them, unless a request came since.
    pub fn message_restored(
        &mut self,
        previous: &MessageSwitch,
        has_text: bool,
        cx: &mut Context<Self>,
    ) {
        self.message.restored(previous, has_text);
        cx.notify();
    }

    /// Forgets the answers to requests that no longer wait.
    fn devices_read(&mut self) {
        let waiting: Vec<u64> = self
            .reading
            .devices
            .iter()
            .map(|request| request.id)
            .collect();
        self.devices.answered.retain(|id| waiting.contains(id));
    }

    /// The devices that wait to be let in to the session's web page, oldest
    /// first, without those the user answered here.
    pub fn devices(&self) -> Vec<&DeviceRequest> {
        self.reading
            .devices
            .iter()
            .filter(|request| !self.devices.answered.contains(&request.id))
            .collect()
    }

    /// Lets in the device of request `id` when `allow`, else turns it away.
    /// The card that asks takes the click only once the user could read the
    /// request ([`crate::devices`]).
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

    /// Lets in the devices with `pairing`, as an engine's seam gives it
    /// (tests).
    #[cfg(test)]
    pub fn set_pairing(&mut self, pairing: Arc<arko::remote::Pairing>) {
        self.devices.pairing = Some(pairing);
    }

    /// The requests waiting in the approval tray, in the order they came,
    /// without those the user answered here.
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

    /// Shows `requests` as the devices that wait to be let in to the web
    /// page (previews and screenshots, where no session runs).
    #[doc(hidden)]
    pub fn show_devices(&mut self, requests: Vec<DeviceRequest>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.reading).devices = requests;
        self.devices_read();
        cx.notify();
    }

    /// Shows `requests` in the approval tray (previews and screenshots,
    /// where no session runs).
    #[doc(hidden)]
    pub fn show_approvals(&mut self, requests: Vec<ApprovalRequest>, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.reading).approvals = requests;
        self.approvals.read(&self.reading.approvals);
        self.follow_requests();
        self.update_indicator(cx);
        cx.notify();
    }

    /// The open questions attached to the message box, which the next
    /// message answers.
    pub fn attached_questions(&self) -> Vec<String> {
        self.questions
            .attached
            .iter()
            .filter(|id| !self.settled_question(id))
            .cloned()
            .collect()
    }

    /// Attaches the open questions to the message box: the next message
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

    /// Takes the questions off the message box again.
    pub fn detach_questions(&mut self, cx: &mut Context<Self>) {
        if !self.questions.attached.is_empty() {
            self.questions.attached.clear();
            cx.notify();
        }
    }

    /// A message that answered the questions `ids` comes back to the message
    /// box, refused, so those still open are attached to it again.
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

    /// The open questions the answer panel hasn't shown yet.
    pub fn unseen_questions(&self) -> Vec<String> {
        self.open_questions()
            .iter()
            .filter(|question| !self.questions.seen.contains(&question.id))
            .map(|question| question.id.clone())
            .collect()
    }

    /// The answer panel shows the open questions.
    pub fn see_questions(&mut self) {
        let open: Vec<String> = self
            .open_questions()
            .iter()
            .map(|question| question.id.clone())
            .collect();
        self.questions.seen.extend(open);
    }

    /// Shows `activity` as the session's (previews and screenshots, where no
    /// session runs).
    #[doc(hidden)]
    pub fn show_activity(&mut self, activity: Activity, cx: &mut Context<Self>) {
        self.activity = activity;
        self.update_indicator(cx);
        cx.notify();
    }

    /// Shows `models` as the session's (previews and screenshots, where no
    /// session runs).
    #[doc(hidden)]
    pub fn show_models(&mut self, models: arko::remote::Models, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.reading).models = models;
        self.apply_reading();
        cx.notify();
    }

    /// Shows `questions` as the agent's open questions (previews and
    /// screenshots, where no session runs).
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

    /// Whether the conversation has started. From then on, another model
    /// for the main agent starts a new conversation that carries this one
    /// over.
    pub fn has_started(&self) -> bool {
        // A new session is created by its first message, and a sample
        // session is an old one.
        self.reading.models.started || self.id.is_none() || self.phase == Phase::Sample
    }

    /// A window shows it (`true`) or stopped showing it.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if shown {
            self.shown += 1;
            // What happened in it out of sight is seen now.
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

    /// Sends `input` to the engine, or keeps it until the session opens.
    /// What it settles here (questions answered or dismissed, requests in
    /// the approval tray answered) is hidden until its verdict comes, and
    /// comes back should the engine refuse it. `Err` says why the session
    /// can't take it.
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

    /// Takes the workers `ids` for ones the user stops now, to close the
    /// session when `closing`. A worker taken already keeps when it was.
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

    /// The workers running that `input` stops, when it is the terminal's
    /// `/stop-workers`. Alone it stops them all, and with an ID that worker
    /// and those under it.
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
            // (A worker has no more leads than there are workers.)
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

    /// Takes what became of the send `id` (`None` when the engine stopped
    /// before it said): what it settled here is settled once it's
    /// accepted, and open again once it's refused. Without a verdict, it
    /// may have gone, so the feed says which of them are still open. A send
    /// of an attempt that gave way to another settles nothing.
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

    /// Refuses what was kept for the session to open, which it never
    /// reads now.
    fn drop_queued(&mut self) {
        for request in self.queued_requests.get_mut().drain(..) {
            if let arko::Request::Send { reply, .. } = request {
                let _ = reply.send(arko::Verdict::closed());
            }
        }
    }

    /// Asks the engine to rename the session (empty: back to its
    /// conversation's name).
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

    /// Asks the engine `request`, made with its reply's sender. The task
    /// gives the answer, or why there is none.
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

    /// Moves the running call `item`, one that [`Reading::movable`] lists, to
    /// the background. The agent goes on, and the call's result reaches it
    /// when its job ends. Why it can't move is told as
    /// [`LiveEvent::Refused`].
    pub fn move_call(&self, item: u64, cx: &mut Context<Self>) {
        let answer = self.request(|reply| arko::Request::MoveCall { item, reply }, cx);
        Self::refuse_on_error(answer, cx);
    }

    /// Stops the background job `job` (as its summary names it) for the
    /// user. Why it can't stop is told as [`LiveEvent::Refused`].
    pub fn stop_job(&self, job: &str, cx: &mut Context<Self>) {
        let Ok(job) = job.parse::<uuid::Uuid>() else {
            return;
        };
        let answer = self.request(|reply| arko::Request::StopJob { job, reply }, cx);
        Self::refuse_on_error(answer, cx);
    }

    /// Tells why `answer` failed, if it does, as [`LiveEvent::Refused`].
    fn refuse_on_error(answer: Task<Result<(), String>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Err(why) = answer.await {
                this.update(cx, |_, cx| cx.emit(LiveEvent::Refused(why)))
                    .ok();
            }
        })
        .detach();
    }

    /// Cuts the conversation back to just before the user's message `item`
    /// and sends `message` in its place (between turns, no worker running).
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

    /// Sends the user's latest message again, for a new reply.
    pub fn regenerate(&self, cx: &App) -> Task<Result<(), String>> {
        self.changes();
        self.request(|reply| arko::Request::Regenerate { reply }, cx)
    }

    /// Notes that the app sent something that changes the conversation.
    fn changes(&self) {
        self.input_epoch.set(self.input_epoch.get() + 1);
    }

    /// How many times the app sent something that changes the conversation.
    /// A read of the conversation made before the latest is out of date.
    pub fn input_epoch(&self) -> u64 {
        self.input_epoch.get()
    }

    /// The current conversation as the session saved it, for an export.
    /// A running session's engine answers once nothing can still add to
    /// it, and says when to export otherwise. One that ended, or didn't
    /// open, is read from what it saved, off the UI thread.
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

    /// Copies the conversation up to the user's message `before` (left
    /// out), or all of it, into a new session: the task gives its id.
    pub fn branch(&self, before: Option<u64>, cx: &App) -> Task<Result<SessionId, String>> {
        let branching = self.request(|reply| arko::Request::Branch { before, reply }, cx);
        cx.background_spawn(async move { branching.await.map(SessionId) })
    }

    /// The entry a branch of this session lists with until the list is read
    /// again: the same mode, folder and model, as the engine copies them.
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

    /// How many tasks drain its feeds (tests): one feed's worth.
    #[cfg(test)]
    pub(crate) fn feed_tasks(&self) -> usize {
        self._feed.len()
    }

    /// Asks the user as the engine's prompter does (tests).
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

    /// The engine asks the user `prompt` as it opens. One the user is
    /// closing doesn't open, so the answer is Cancel, with no dialog.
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

    /// The prompt waiting for the user, if any.
    pub fn prompt(&self) -> Option<&PromptKind> {
        self.prompt.as_ref().map(|(_, prompt)| &prompt.kind)
    }

    /// Which prompt waits for the user, if any.
    pub fn prompt_id(&self) -> Option<PromptId> {
        self.prompt.as_ref().map(|(id, _)| *id)
    }

    /// Answers the prompt `id`, if it still waits. Returns whether it did.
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

    /// What closing it would stop, as its status says now.
    pub fn running_work(&self) -> arko::QuitAsk {
        arko::QuitAsk {
            jobs: self.reading.jobs.clone(),
            workers: self.reading.workers_running.clone(),
        }
    }

    /// The engine asks before quitting: the jobs and workers it would stop.
    pub fn quit_ask(&self) -> Option<&arko::QuitAsk> {
        self.quit_ask.as_ref()
    }

    /// Closes it, stopping the jobs and workers in `agreed` (what the user
    /// agreed to stop). Should the engine find more running, it asks
    /// ([`LiveEvent::QuitAsked`]).
    pub fn close(&mut self, agreed: arko::QuitAsk, cx: &mut Context<Self>) {
        self.sharing_epoch
            .set(self.sharing_epoch.get().wrapping_add(1));
        if matches!(self.phase, Phase::Opening | Phase::Open | Phase::Closing) {
            let workers: Vec<String> = agreed.workers.iter().map(|(id, _)| id.clone()).collect();
            self.stopping(&workers, true);
        }
        match &self.phase {
            Phase::Opening => {
                // It hasn't opened: it closes as soon as it does, without
                // sending what waited for it (a new session's first message
                // would still go to the model). A question it asks before it
                // opens is answered: don't open.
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

    /// The user doesn't want to close it after all.
    pub fn cancel_close(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Closing {
            self.phase = Phase::Open;
        }
        self.stops.retain(|stop| !stop.closing);
        self.quit_ask = None;
        self.quit_agreed = None;
        cx.notify();
    }

    /// The user agrees to stop what the engine asked about.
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
            // What it found running is what the user agreed to stop.
            self.close(ask, cx);
        } else {
            self.quit_ask = Some(ask);
            cx.emit(LiveEvent::QuitAsked);
        }
    }
}

/// What the window says when Arko stopped before it said what became of a
/// send, which may have gone.
pub const NO_VERDICT: &str =
    "Arko stopped before saying whether it went. Check the transcript before you send it again.";

/// What the window says when Arko stopped without saying how, which ended
/// the session.
const STOPPED: &str = "Arko stopped unexpectedly. Open the session to go on.";

/// Sends `input`, a quit, in order with what was sent before it. Nothing
/// waits for its verdict.
fn quit(input: arko::Input) -> arko::Request {
    let (reply, _) = oneshot::channel();
    arko::Request::Send { input, reply }
}

/// The first words of `text`, cut as arko cuts a session's name, as a new
/// session's title until the engine names it.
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

/// The model of the conversation the next message goes to, as `/model`
/// takes it, and its effort when arko says it. They differ from those new
/// conversations start on after `/resume` went back to a conversation on
/// another model or effort. (An Arko that doesn't say the conversation's
/// model gives the new conversations'.)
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

/// Why a session didn't open, for the user.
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

    /// A session the backend refuses (open in a terminal) says why, and
    /// isn't counted among those running.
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

    /// The session tells of the turns that end and of the questions that
    /// come, each once. The questions answered here leave its open
    /// questions at once.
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
        // Until the status says so, and after.
        apply(cx, false, &["q2"]);
        assert!(cx.read(|cx| session.read(cx).open_questions().is_empty()));
        apply(cx, false, &[]);
        assert!(!indicator(cx).question);
    }

    /// Include message describes the draft, which a reopen (a switch
    /// between Chat and Agent) keeps. A request from the new engine is new
    /// to it, so the switch shows, off, and the draft stays out of the
    /// answer.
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
            // Answering reads the box again.
            session.message_edited(true, cx);
            assert_eq!((shown, session.message_switch().includes()), (true, false));
        });
    }

    /// Arko numbers each engine's requests from a1, so the next engine's a1
    /// is another request. It starts a manual choice over, as a new request
    /// does.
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

    /// A message the user starts after the new engine's request goes with
    /// its answer, as it would with the same engine.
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

    /// The session tells of each request that comes to the approval tray
    /// once. Those answered here leave its tray at once, and those whose
    /// answer can't go, or the engine refuses, stay or come back.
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
        // A session that failed keeps them.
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
        // Until the status says so, and after.
        apply(cx, &["a2"]);
        assert!(waiting(cx).is_empty());
        apply(cx, &[]);
        assert_eq!(heard.borrow().len(), 2);
    }

    /// What the engine says in a burst (here 4,000 changes of the turn's
    /// state and 50 statuses, sent from another thread) reaches the
    /// interface in a change or two, at most one a frame, whatever its size.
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
        // It has subscribed (in the background) and taken the feed as it was.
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

    /// The feed tells of a worker's end once, when it happens, with the
    /// worker's whole error. A worker that had ended when the session opened
    /// is no news.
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

    /// A worker that stops with a reason, such as an error a message may get
    /// past, is told of once with its whole reason, also when a message sets
    /// it going again before the app draws its next frame. A stop without a
    /// reason is told of by nothing.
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

    /// A stop the user asks for in the app, of a worker and the workers
    /// under it, or of them all, is no news, nor is one of closing the
    /// session. Another stop with a reason is, and so is the next stop of a
    /// worker the user stopped before, one a refused send named, and one
    /// that came before the user asked.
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
        // r1 and the worker under it.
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
        // r1 goes on with a message, and stops at an error.
        workers(cx, vec![running("r1", None)], &[]);
        workers(cx, vec![stopped("r1", None, ERROR)], &["r1"]);
        assert_eq!(*heard.borrow(), ["r3", "r1"]);
        // All of them.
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
        // A send the session refused stopped nothing.
        workers(cx, vec![running("r5", None)], &[]);
        send(cx, "/stop-workers r5");
        session.update(cx, |session, _| session.drop_queued());
        cx.run_until_parked();
        workers(cx, vec![stopped("r5", None, ERROR)], &["r5"]);
        assert_eq!(*heard.borrow(), ["r3", "r1", "r5"]);
        // A stop that came before the user asked, which the app hadn't
        // drawn yet, is the engine's own.
        let before = |mut summary: WorkerSummary| {
            summary.ended_at = summary.ended_at.map(|ended| ended - 1_000);
            summary
        };
        workers(cx, vec![running("r7", None)], &[]);
        send(cx, "/stop-workers r7");
        workers(cx, vec![before(stopped("r7", None, ERROR))], &["r7"]);
        assert_eq!(*heard.borrow(), ["r3", "r1", "r5", "r7"]);
        // Closing the session stops the workers running, and one that
        // stopped before says so.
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
        // A worker the agreement didn't name, which Arko asks about, isn't
        // the user's to stop until they agree.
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
